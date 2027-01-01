#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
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

const BASE_URL: &str = "https://colorizedmangas.com";
const SOURCE_ID: i64 = 2_348_696_469_980_851_942;
const NULL_POINTER: &str = "java.lang.NullPointerException: null";

static CHAPTER_NUMBER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\d+(\.\d+)?").ok());

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text_or_none(el: ElementRef<'_>) -> Option<String> {
    let text = jsoup_text(el);
    (!text.is_empty()).then_some(text)
}

pub struct ColorizedMangas {
    info: SourceInfo,
    net: Net,
}

impl ColorizedMangas {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Colorized Mangas".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Colorized Mangas ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn list_page(&self) -> Result<Vec<SManga>, SourceError> {
        let (doc, base) = self.get_document(&format!("{BASE_URL}/")).await?;
        parse_manga_list(&doc, &base)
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

#[async_trait]
impl Source for ColorizedMangas {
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
            mangas: self.list_page().await?,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.popular(page).await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut mangas = self.list_page().await?;
        if !query.trim().is_empty() {
            let needle = query.trim().to_lowercase();
            mangas.retain(|manga| {
                manga
                    .title
                    .as_deref()
                    .is_some_and(|title| title.to_lowercase().contains(&needle))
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
        let (doc, base) = self
            .get_document(&format!("{BASE_URL}{}", manga.url))
            .await?;
        let mut updated = parse_manga_details(&doc, &base, manga)?;
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: parse_chapter_list(&doc, &base)?,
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
        let (doc, base) = self
            .get_document(&format!("{BASE_URL}{}", chapter.url))
            .await?;
        Ok(doc
            .select(&selector("main img[src*=pages]")?)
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
            .ok_or_else(|| SourceError::Other(NULL_POINTER.to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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

fn parse_manga_list(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let link_selector = selector("div.lib-color-view a[href], div.lib-bw-view a[href]")?;
    let title_selector = selector("h3")?;
    let image_selector = selector("img")?;
    let mut seen = std::collections::HashSet::new();
    let mut mangas = Vec::new();
    for element in doc.select(&link_selector) {
        let href = element
            .attr("href")
            .unwrap_or_default()
            .trim_end_matches('/');
        let slug = href.rsplit('/').next().unwrap_or_default();
        if slug.is_empty() || !seen.insert(slug.to_owned()) {
            continue;
        }
        let Some(title) = element
            .select(&title_selector)
            .next()
            .and_then(text_or_none)
        else {
            continue;
        };
        mangas.push(SManga {
            url: format!("/{slug}"),
            title: Some(title),
            thumbnail_url: element
                .select(&image_selector)
                .next()
                .map(|image| abs_url(base, image, "src")),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn parse_manga_details(doc: &Html, base: &Url, manga: SManga) -> Result<SManga, SourceError> {
    let aside = doc
        .select(&selector("aside")?)
        .next()
        .ok_or_else(|| SourceError::Other(NULL_POINTER.to_owned()))?;
    let heading = aside
        .select(&selector("h1")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other(NULL_POINTER.to_owned()))?;
    let title = heading.strip_prefix("Colorized").unwrap_or(&heading).trim();
    let thumbnail_url = aside
        .select(&selector("img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    let author = author_of(aside)?;
    let genre = aside
        .select(&selector(r"p.text-\[11px\]")?)
        .next()
        .map(jsoup_text)
        .map(|text| {
            text.split('·')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        });
    let description = aside
        .select(&selector("p.border-t")?)
        .next()
        .and_then(text_or_none);
    Ok(SManga {
        title: Some(title.to_owned()),
        thumbnail_url,
        author,
        genre,
        description,
        status: 0,
        ..manga
    })
}

fn author_of(aside: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let term_selector = selector("dl > div dt")?;
    for term in aside.select(&term_selector) {
        if jsoup_text(term).to_lowercase().contains("author")
            && let Some(element) = term.next_siblings().find_map(ElementRef::wrap)
            && element.value().name() == "dd"
        {
            return Ok(text_or_none(element));
        }
    }
    Ok(None)
}

fn parse_chapter_list(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let link_selector = selector("div.space-y-4 section div.space-y-2 > a")?;
    let number_selector = selector("span.font-bold")?;
    let title_selector = selector("div.truncate")?;
    let mut chapters = Vec::new();
    for element in doc.select(&link_selector) {
        let number = element
            .select(&number_selector)
            .next()
            .and_then(text_or_none);
        let title = element
            .select(&title_selector)
            .next()
            .and_then(text_or_none);
        if number.is_none() && title.is_none() {
            continue;
        }
        let name = chapter_name(number.as_deref(), title.as_deref());
        let source = number.as_deref().or(title.as_deref()).unwrap_or_default();
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, element, "href")),
            name,
            chapter_number: chapter_number(source),
            ..SChapter::default()
        });
    }
    chapters.sort_by(|a, b| {
        b.chapter_number
            .total_cmp(&a.chapter_number)
            .then_with(|| b.name.cmp(&a.name))
    });
    Ok(chapters)
}

fn chapter_name(number: Option<&str>, title: Option<&str>) -> String {
    match (number, title) {
        (Some(number), Some(title)) => {
            if title.eq_ignore_ascii_case(number) {
                number.to_owned()
            } else {
                format!("{number} - {title}")
            }
        }
        (Some(number), None) => number.to_owned(),
        (None, Some(title)) => title.to_owned(),
        (None, None) => String::new(),
    }
}

fn chapter_number(source: &str) -> f32 {
    CHAPTER_NUMBER_RE
        .as_ref()
        .and_then(|regex| regex.find(source))
        .and_then(|found| found.as_str().parse::<f32>().ok())
        .unwrap_or(-1.0)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_numbers_come_from_the_first_number() {
        assert_eq!(
            chapter_number("Chapter 12.5 extra").to_bits(),
            12.5_f32.to_bits()
        );
        assert_eq!(chapter_number("no number").to_bits(), (-1.0_f32).to_bits());
        assert_eq!(chapter_number("2").to_bits(), 2.0_f32.to_bits());
    }

    #[test]
    fn chapter_names_join_number_and_title() {
        assert_eq!(chapter_name(Some("12"), Some("The End")), "12 - The End");
        assert_eq!(chapter_name(Some("12"), Some("12")), "12");
        assert_eq!(chapter_name(None, Some("Bonus")), "Bonus");
    }
}
