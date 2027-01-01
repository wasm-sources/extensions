mod markdown;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::escape_markdown;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.superhq.net";
const SOURCE_ID: i64 = 8_618_551_173_246_946_816;
const NAME: &str = "SuperHQ";
const FILTER_HINT: &str = "Toque em 'Redefinir' para carregar os filtros";

pub struct SuperHQ {
    info: SourceInfo,
    net: Net,
}

impl SuperHQ {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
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

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((document, base))
    }

    async fn get_listing(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_doc(url).await?;
        let host = Url::parse(BASE_URL)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_default();
        let article_selector = selector("section.post-list-grade article.item-post-grade")?;
        let link_selector = selector(".entry-title a")?;
        let image_selector = selector(".entry-featured-media img")?;
        let next_selector = selector(".wp-pagenavi a.larger")?;
        let mut mangas = Vec::new();
        for article in document.select(&article_selector) {
            let link = article.select(&link_selector).next().ok_or_else(npe)?;
            let href = abs_url(&base, link, "href");
            if Url::parse(&href)
                .ok()
                .and_then(|url| url.host_str().map(str::to_owned))
                .as_deref()
                != Some(host.as_str())
            {
                continue;
            }
            let thumbnail_url = article
                .select(&image_selector)
                .next()
                .and_then(|image| cover_url(&base, image));
            mangas.push(SManga {
                url: strip_domain(&href),
                title: Some(jsoup_text(link)),
                thumbnail_url,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: document.select(&next_selector).next().is_some(),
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

fn npe() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            scraper::Node::Text(text) => Some(text.text.as_ref()),
            scraper::Node::Element(element) if element.name() == "br" => Some(" "),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn attr_or_null(element: ElementRef<'_>, attr: &str) -> Option<String> {
    element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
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

fn image_url(base: &Url, element: ElementRef<'_>) -> Option<String> {
    let attr = if element.attr("data-lazy-src").is_some() {
        "data-lazy-src"
    } else {
        "src"
    };
    let url = abs_url(base, element, attr);
    url.starts_with("http").then_some(url)
}

fn cover_url(base: &Url, element: ElementRef<'_>) -> Option<String> {
    let srcset =
        attr_or_null(element, "data-lazy-srcset").or_else(|| attr_or_null(element, "srcset"));
    if let Some(srcset) = srcset {
        let mut best: Option<Vec<&str>> = None;
        let mut best_width: i64 = i64::MIN;
        for candidate in srcset.split(',') {
            let parts: Vec<&str> = candidate.trim().split(' ').collect();
            let width = parts
                .get(1)
                .and_then(|descriptor| descriptor.strip_suffix('w'))
                .and_then(|width| width.parse::<i64>().ok())
                .unwrap_or(0);
            if best.is_none() || width > best_width {
                best_width = width;
                best = Some(parts);
            }
        }
        if let Some(parts) = best {
            return parts.first().map(|url| (*url).to_owned());
        }
    }
    image_url(base, element)
}

fn gallery_images(base: &Url, entry: ElementRef<'_>) -> Result<Vec<String>, SourceError> {
    let image_selector = selector("img")?;
    let mut seen = HashSet::new();
    let mut images = Vec::new();
    for image in entry.select(&image_selector) {
        let Some(url) = image_url(base, image) else {
            continue;
        };
        if !url.contains("/galerias/") {
            continue;
        }
        if seen.insert(url.clone()) {
            images.push(url);
        }
    }
    Ok(images)
}

fn gallery_link(base: &Url, entry: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let link_selector = selector("a[href*=\"/galerias/\"]")?;
    Ok(entry
        .select(&link_selector)
        .next()
        .map(|link| abs_url(base, link, "href")))
}

fn summary(document: &Html) -> Result<Option<String>, SourceError> {
    let strong_selector = selector(".entry.single strong")?;
    let Some(strong) = document
        .select(&strong_selector)
        .find(|element| jsoup_text(*element).starts_with("RESUMO"))
    else {
        return Ok(None);
    };
    let Some(paragraph) = strong.parent().and_then(ElementRef::wrap) else {
        return Ok(None);
    };
    let own = own_text(paragraph);
    if !own.is_empty() {
        return Ok(Some(own));
    }
    let next = paragraph
        .next_siblings()
        .find_map(ElementRef::wrap)
        .map(jsoup_text)
        .filter(|text| !text.is_empty());
    Ok(next)
}

fn parse_details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = document
        .select(&selector(".page-title h1")?)
        .next()
        .ok_or_else(npe)?;
    let thumbnail_url = match document
        .select(&selector("meta[property=\"og:image\"]")?)
        .next()
    {
        Some(meta) => Some(abs_url(base, meta, "content")),
        None => document
            .select(&selector(".entry.single img")?)
            .next()
            .and_then(|image| image_url(base, image)),
    };
    let mut genres: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for genre in document
        .select(&selector("ul.cats a")?)
        .chain(document.select(&selector(".page-title ul.tags a")?))
    {
        let name = jsoup_text(genre);
        if seen.insert(name.clone()) {
            genres.push(name);
        }
    }
    let genre = Some(genres.join(", ")).filter(|joined| !joined.is_empty());
    let description = summary(document)?.map(|text| escape_markdown(text.trim()));
    Ok(SManga {
        title: Some(jsoup_text(title)),
        thumbnail_url,
        genre,
        description,
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        ..SManga::default()
    })
}

fn parse_instant(date: Option<&str>) -> i64 {
    let Some(date) = date else {
        return 0;
    };
    DateTime::parse_from_rfc3339(date).map_or(0, |instant| instant.timestamp_millis())
}

fn listing_url(page: i32, query: &str, category: Option<&str>) -> String {
    let mut segments: Vec<String> = Vec::new();
    if query.is_empty()
        && let Some(category) = category
    {
        segments.push("category".to_owned());
        segments.push(category.to_owned());
    }
    if page > 1 {
        segments.push("page".to_owned());
        segments.push(page.to_string());
    }
    let path = if segments.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", segments.join("/"))
    };
    let mut url = format!("{BASE_URL}{path}");
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    if !query.is_empty() {
        pairs.push(("s", query));
        if let Some(category) = category {
            pairs.push(("category_name", category));
        }
    }
    if !pairs.is_empty() {
        url.push('?');
        url.push_str(
            &url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(pairs)
                .finish(),
        );
    }
    url
}

#[async_trait]
impl Source for SuperHQ {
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
        self.get_listing(&listing_url(page, "", None)).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.get_listing(&listing_url(page, query.trim(), None))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let entry = document
            .select(&selector(".entry.single")?)
            .next()
            .ok_or_else(npe)?;
        let chapter_list =
            if gallery_images(&base, entry)?.is_empty() && gallery_link(&base, entry)?.is_none() {
                Vec::new()
            } else {
                let published = document
                    .select(&selector("meta[property=\"article:published_time\"]")?)
                    .next()
                    .and_then(|meta| meta.attr("content"));
                vec![SChapter {
                    url: manga.url.clone(),
                    name: "Capítulo".to_owned(),
                    date_upload: parse_instant(published),
                    ..SChapter::default()
                }]
            };
        let mut details = parse_details(&document, &base)?;
        details.url = manga.url;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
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
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (mut images, gallery) = {
            let (document, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
            let entry = document
                .select(&selector(".entry.single")?)
                .next()
                .ok_or_else(npe)?;
            let images = gallery_images(&base, entry)?;
            let gallery = if images.is_empty() {
                gallery_link(&base, entry)?
            } else {
                None
            };
            (images, gallery)
        };
        if images.is_empty() {
            let Some(gallery) = gallery else {
                return Ok(Vec::new());
            };
            let (gallery_document, gallery_base) = self.get_doc(&gallery).await?;
            images = gallery_document
                .select(&selector("td img")?)
                .map(|image| abs_url(&gallery_base, image, "src"))
                .collect();
        }
        Ok(images
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.clone()),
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
    fn listing_urls_follow_the_page_and_query() {
        assert_eq!(listing_url(1, "", None), "https://www.superhq.net/");
        assert_eq!(listing_url(2, "", None), "https://www.superhq.net/page/2");
        assert_eq!(
            listing_url(1, "love", None),
            "https://www.superhq.net/?s=love"
        );
        assert_eq!(
            listing_url(2, "love", None),
            "https://www.superhq.net/page/2?s=love"
        );
    }

    #[test]
    fn a_category_without_a_query_becomes_a_path() {
        assert_eq!(
            listing_url(1, "", Some("hentai")),
            "https://www.superhq.net/category/hentai"
        );
        assert_eq!(
            listing_url(2, "", Some("hentai")),
            "https://www.superhq.net/category/hentai/page/2"
        );
    }

    #[test]
    fn a_query_keeps_the_category_as_a_parameter() {
        assert_eq!(
            listing_url(1, "love", Some("hentai")),
            "https://www.superhq.net/?s=love&category_name=hentai"
        );
    }
}
