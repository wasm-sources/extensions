mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::html::{
    abs_url, attr_url, doc_base_url, joined_text, jsoup_text, own_text, selector, strip_domain,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://onlythebesthentai.com";
const SOURCE_ID: i64 = 5_862_792_365_006_156_918;

pub struct OnlyTheBestHentai {
    info: SourceInfo,
    net: Net,
}

fn clean_title(text: &str) -> String {
    let trimmed = text.trim_end();
    if let Some(stripped) = trimmed.strip_suffix(']')
        && let Some(open) = stripped.rfind('[')
        && !stripped[open + 1..].is_empty()
        && stripped[open + 1..].chars().all(|ch| ch.is_ascii_digit())
    {
        return trimmed[..open].trim_end().to_owned();
    }
    trimmed.to_owned()
}

fn digits(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

fn parse_instant(text: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(text).map_or(0, |date| date.timestamp_millis())
}

fn best_image_url(base: &Url, image: ElementRef<'_>) -> String {
    let srcset = image.attr("srcset").unwrap_or_default().trim();
    if !srcset.is_empty() {
        let mut best: Option<(&str, i64)> = None;
        for entry in srcset.split(',').map(str::trim) {
            let width = entry
                .split_ascii_whitespace()
                .next_back()
                .and_then(|token| token.strip_suffix('w'))
                .and_then(|width| width.parse::<i64>().ok())
                .unwrap_or(0);
            if best.is_none_or(|(_, best_width)| width > best_width) {
                best = Some((entry, width));
            }
        }
        let url = best
            .and_then(|(entry, _)| entry.split_ascii_whitespace().next())
            .unwrap_or_default();
        if !url.is_empty() {
            return url.to_owned();
        }
    }
    abs_url(base, image, "src")
}

fn containers_with_label<'a>(
    doc: &'a Html,
    label: &str,
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let containers = selector(".manga-tags-container")?;
    let labels = selector(".manga-tags-label")?;
    let needle = label.to_lowercase();
    Ok(doc
        .select(&containers)
        .filter(|container| {
            container
                .select(&labels)
                .any(|element| own_text(element).to_lowercase().contains(&needle))
        })
        .collect())
}

fn tag_text(doc: &Html, label: &str) -> Result<String, SourceError> {
    let tags = selector(".tag-button")?;
    Ok(joined_text(
        containers_with_label(doc, label)?
            .iter()
            .flat_map(|container| container.select(&tags)),
    ))
}

fn build_description(doc: &Html) -> Result<String, SourceError> {
    let mut out = String::new();
    let parodies = tag_text(doc, "Parody")?;
    if !parodies.is_empty() {
        out.push_str("Parody: ");
        out.push_str(&parodies);
        out.push('\n');
    }
    let characters = tag_text(doc, "Characters")?;
    if !characters.is_empty() {
        out.push_str("Characters: ");
        out.push_str(&characters);
        out.push('\n');
    }
    let pages = containers_with_label(doc, "Pages")?
        .first()
        .map_or_default(|container| digits(&jsoup_text(*container)));
    if !pages.is_empty() {
        out.push_str("Pages: ");
        out.push_str(&pages);
        out.push('\n');
    }
    let body = doc
        .select(&selector(".manga-info p")?)
        .next()
        .map(jsoup_text)
        .map_or_default(|text| {
            text.strip_prefix("Description:")
                .map_or_else(|| text.clone(), |rest| rest.trim().to_owned())
        });
    if !body.is_empty() {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&body);
    }
    Ok(out.trim().to_owned())
}

fn page_count(doc: &Html) -> Result<Option<usize>, SourceError> {
    let containers = selector(".manga-tags-container")?;
    let labels = selector(".manga-tags-label")?;
    for container in doc.select(&containers) {
        let Some(label) = container.select(&labels).next() else {
            continue;
        };
        if !jsoup_text(label).starts_with("Pages") {
            continue;
        }
        let count: String = jsoup_text(container)
            .chars()
            .filter(char::is_ascii_digit)
            .collect();
        return Ok(count.parse().ok());
    }
    Ok(None)
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = doc
        .select(&selector("h1.manga-title")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let thumbnail_url = doc
        .select(&selector(".manga-box .manga-img img")?)
        .next()
        .and_then(|image| attr_url(base, image, "src"));
    Ok(SManga {
        title: Some(jsoup_text(title)),
        thumbnail_url,
        genre: Some(tag_text(doc, "Tags")?),
        author: Some(tag_text(doc, "Artist")?),
        description: Some(build_description(doc)?),
        status: 2,
        ..SManga::default()
    })
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let articles = selector("article.post")?;
    let title_links = selector(".blog-entry-title a, .entry-title a")?;
    let thumbnails = selector(".nv-post-thumbnail-wrap img")?;
    let mut mangas = Vec::new();
    for article in doc.select(&articles) {
        let link = article
            .select(&title_links)
            .next()
            .ok_or_else(|| SourceError::Other("missing title link".to_owned()))?;
        let title = clean_title(&jsoup_text(link));
        let thumbnail_url = article
            .select(&thumbnails)
            .next()
            .and_then(|image| attr_url(base, image, "src"));
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(title),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc
            .select(&selector("a.next.page-numbers")?)
            .next()
            .is_some(),
    })
}

impl OnlyTheBestHentai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Only The Best Hentai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Only The Best Hentai ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch(&self, url: String) -> Result<Response, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let body = response.text();
        let head = String::from_utf8_lossy(
            body.as_bytes()
                .get(..512.min(body.len()))
                .ok_or_else(|| SourceError::Other("invalid as_bytes() index".to_owned()))?,
        );
        if head.contains("One moment, please") || head.contains("wsidchk") {
            return Err(SourceError::Other(
                "Bot protection detected. Open this source in WebView to solve the challenge, then return to Mihon."
                    .to_owned(),
            ));
        }
        Ok(response)
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url, Response), SourceError> {
        let response = self.fetch(url).await?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base, response))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }
}

#[async_trait]
impl Source for OnlyTheBestHentai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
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
        let path = if page > 1 {
            format!("{BASE_URL}/page/{page}/")
        } else {
            format!("{BASE_URL}/")
        };
        let (doc, base, _) = self.get_document(path).await?;
        parse_manga_list(&doc, &base)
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
        let url = if query.trim().is_empty() {
            if page > 1 {
                format!("{BASE_URL}/page/{page}/")
            } else {
                format!("{BASE_URL}/")
            }
        } else {
            let mut params = vec![("s", query.to_owned())];
            if page > 1 {
                params.push(("paged", page.to_string()));
            }
            let query = form_urlencoded::Serializer::new(String::new())
                .extend_pairs(params.iter().map(|(key, value)| (*key, value.as_str())))
                .finish();
            format!("{BASE_URL}/?{query}")
        };
        let (doc, base, _) = self.get_document(url).await?;
        parse_manga_list(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, response) = self.get_document(Self::manga_url(&manga)).await?;
        let mut details = parse_details(&doc, &base)?;
        details.initialized = true;
        let count = page_count(&doc)?;
        let name = count.map_or_else(
            || "Chapter".to_owned(),
            |count| format!("Chapter [{count} pages]"),
        );
        let date_upload = doc
            .select(&selector("meta[property='article:published_time']")?)
            .next()
            .map_or(0, |meta| {
                parse_instant(meta.attr("content").unwrap_or_default())
            });
        let chapter = SChapter {
            url: strip_domain(&response.url),
            name,
            chapter_number: 1.0,
            date_upload,
            ..SChapter::default()
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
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
        let (doc, base, _) = self.get_document(Self::chapter_url(chapter)).await?;
        Ok(doc
            .select(&selector(
                ".manga-gallery-wrapper figure.wp-block-image img",
            )?)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(best_image_url(&base, image)),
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
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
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
            .send(Request::get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_cleanup_drops_a_trailing_count() {
        assert_eq!(clean_title("Some Title [12]"), "Some Title");
        assert_eq!(clean_title("Some Title [12]  "), "Some Title");
        assert_eq!(clean_title("Some Title [x]"), "Some Title [x]");
        assert_eq!(clean_title("Vol. 2 [3] (4)"), "Vol. 2 [3] (4)");
    }

    #[test]
    fn digits_keeps_only_ascii_numbers() {
        assert_eq!(digits("Pages: 36 / 4"), "364");
    }

    #[test]
    fn instant_parses_rfc3339() {
        assert_eq!(
            parse_instant("2026-11-26T10:10:00+00:00"),
            1_795_687_800_000
        );
        assert_eq!(parse_instant("not a date"), 0);
    }

    #[test]
    fn best_image_url_picks_the_widest_srcset_entry() {
        let doc = Html::parse_document(
            "<img src='/a-300x200.jpg' srcset='/a-300x200.jpg 300w, /a.jpg 1200w, /a-600x400.jpg 600w'>",
        );
        let base = Url::parse("https://example.org/page/").unwrap();
        let image = doc.select(&selector("img").unwrap()).next().unwrap();
        assert_eq!(best_image_url(&base, image), "/a.jpg");
    }

    #[test]
    fn best_image_url_falls_back_to_src() {
        let doc = Html::parse_document("<img src='/a.jpg'>");
        let base = Url::parse("https://example.org/page/").unwrap();
        let image = doc.select(&selector("img").unwrap()).next().unwrap();
        assert_eq!(best_image_url(&base, image), "https://example.org/a.jpg");
    }

    #[test]
    fn normalize_whitespace_collapses_runs() {
        assert_eq!(crate::html::normalize_whitespace("x  y"), "x y");
    }
}
