#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod filters;
mod parse;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{
    AGE_RATING_POSITION, AGE_RATINGS, SORT_POSITION, SORTS, STATUS_POSITION, STATUSES,
    TYPE_POSITION, TYPES, YEAR_POSITION, YEARS, filters, selected,
};
use crate::parse::{
    abs_url, img_attr, jsoup_text, parse_catalog, parse_chapters, parse_manga_details, selector,
    strip_domain,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manga-shi.org";
const SOURCE_ID: i64 = 735_260_312_965_788_798;
const POPULAR_SORT: &str = "popular";
const LATEST_SORT: &str = "updated";

const QUERY_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'<')
    .add(b'>')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

pub struct MangaShi {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

struct ChapterPages {
    chapters: Vec<SChapter>,
    next: Option<String>,
}

impl MangaShi {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Manga-shi".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Manga-shi ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Some(host) = Url::parse(BASE_URL)
            .ok()
            .and_then(|base| base.host_str().map(str::to_owned))
        else {
            return Ok(None);
        };
        if url.host_str() != Some(host.as_str()) {
            return Ok(None);
        }
        let mut segments = url.path_segments().into_iter().flatten();
        if segments.next() != Some("manga") {
            return Ok(None);
        }
        let Some(slug) = segments.next().filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/manga/{slug}/"),
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }

    async fn catalog(&self, page: i32, sort: String) -> Result<MangasPage, SourceError> {
        let url = catalog_url(page, &sort, "", "", "", "", "")?;
        let (doc, base) = self.get_doc(&url).await?;
        parse_catalog(&doc, &base)
    }

    async fn server_chapter_page(
        &self,
        url: &str,
        now_ms: i64,
    ) -> Result<ChapterPages, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let body = response.text();
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
        let fragment = Html::parse_fragment(&body);
        let link_sel = selector(r#"a[href*="/glava"]"#)?;
        let chapters = parse_chapters(fragment.select(&link_sel), &base, now_ms);
        let next = next_chapter_query(&fragment)?;
        Ok(ChapterPages { chapters, next })
    }
}

struct MangaPage {
    details: SManga,
    chapters: Vec<SChapter>,
    prefix: Option<String>,
    next: Option<String>,
}

fn catalog_url(
    page: i32,
    sort: &str,
    status: &str,
    manga_type: &str,
    age_rating: &str,
    year: &str,
    query: &str,
) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    url.set_path("/catalog/");
    let pairs: [(&str, String); 9] = [
        ("sort", sort.to_owned()),
        ("status", status.to_owned()),
        ("type", manga_type.to_owned()),
        ("age_rating", age_rating.to_owned()),
        ("year", year.to_owned()),
        ("chapters_min", String::new()),
        ("chapters_max", String::new()),
        ("q", query.to_owned()),
        ("page", page.to_string()),
    ];
    url.set_query(Some(&query_pairs(&pairs)));
    Ok(url.to_string())
}

fn query_pairs(pairs: &[(&str, String)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{key}={}", utf8_percent_encode(value, QUERY_ENCODE_SET)))
        .collect::<Vec<_>>()
        .join("&")
}

fn next_chapter_query(doc: &Html) -> Result<Option<String>, SourceError> {
    let nav_sel = selector("nav.flex")?;
    let link_sel = selector("a")?;
    for nav in doc.select(&nav_sel) {
        for link in nav.select(&link_sel) {
            let is_last_child = nav
                .children()
                .filter_map(scraper::ElementRef::wrap)
                .last()
                .is_some_and(|last| last.id() == link.id());
            if !is_last_child {
                continue;
            }
            let text = jsoup_text(link);
            if !text.contains("Дальше") {
                continue;
            }
            let href = link.attr("href").unwrap_or("");
            return Ok(Some(substring_after(href, '?')));
        }
    }
    Ok(None)
}

fn substring_after(text: &str, delimiter: char) -> String {
    text.split_once(delimiter)
        .map_or_else(|| text.to_owned(), |(_, after)| after.to_owned())
}

#[async_trait]
impl Source for MangaShi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters())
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
        self.catalog(page, POPULAR_SORT.to_owned()).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalog(page, LATEST_SORT.to_owned()).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        let sort = selected(changes, SORT_POSITION, &SORTS, 3);
        let status = selected(changes, STATUS_POSITION, &STATUSES, 0);
        let manga_type = selected(changes, TYPE_POSITION, &TYPES, 0);
        let age_rating = selected(changes, AGE_RATING_POSITION, &AGE_RATINGS, 0);
        let year = selected(changes, YEAR_POSITION, &YEARS, 0);
        let url = catalog_url(page, &sort, &status, &manga_type, &age_rating, &year, query)?;
        let (doc, base) = self.get_doc(&url).await?;
        parse_catalog(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let now_ms = (self.now)();
        let page = self.manga_page(&manga.url, now_ms).await?;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: page.details,
                chapters,
                related: None,
            });
        }
        let mut chapter_list = page.chapters;
        let mut next = page.next;
        while let (Some(prefix), Some(query)) = (page.prefix.as_ref(), next.clone()) {
            let pages = self
                .server_chapter_page(&format!("{prefix}{query}"), now_ms)
                .await?;
            chapter_list.extend(pages.chapters);
            next = pages.next;
        }
        Ok(MangaUpdate {
            manga: page.details,
            chapters: chapter_list,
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
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let sel = selector("img.reader-image")?;
        Ok(doc
            .select(&sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(img_attr(&base, img)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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

impl MangaShi {
    async fn manga_page(&self, manga_url: &str, now_ms: i64) -> Result<MangaPage, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{manga_url}")).await?;
        let details = parse_manga_details(&doc, &base, manga_url)?;
        let list_sel = selector(r#"#chapters-list > a[href*="/glava"]"#)?;
        let chapters = parse_chapters(doc.select(&list_sel), &base, now_ms);
        let load_more_sel = selector("#chapters-load-more a")?;
        let hx_get = doc
            .select(&load_more_sel)
            .next()
            .map(|link| abs_url(&base, link, "hx-get"))
            .filter(|href| !href.is_empty());
        let (prefix, next) = match hx_get {
            Some(href) => {
                let stripped = strip_domain(&href);
                let path = stripped
                    .split_once('?')
                    .map_or(stripped.as_str(), |(path, _)| path);
                (
                    Some(format!("{BASE_URL}{path}?")),
                    Some(substring_after(&stripped, '?')),
                )
            }
            None => (None, None),
        };
        Ok(MangaPage {
            details,
            chapters,
            prefix,
            next,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_urls_keep_the_kotlin_query_order() {
        let url = catalog_url(2, "popular", "", "", "", "", "a b").unwrap();
        assert_eq!(
            url,
            "https://manga-shi.org/catalog/?sort=popular&status=&type=&age_rating=&year=&chapters_min=&chapters_max=&q=a%20b&page=2"
        );
        let filtered = catalog_url(1, "rating", "ONGOING", "MANGA", "sfw", "2024", "").unwrap();
        assert_eq!(
            filtered,
            "https://manga-shi.org/catalog/?sort=rating&status=ONGOING&type=MANGA&age_rating=sfw&year=2024&chapters_min=&chapters_max=&q=&page=1"
        );
    }

    #[test]
    fn query_suffixes_split_on_the_first_question_mark() {
        assert_eq!(
            substring_after("?chapter_sort=latest&page=3", '?'),
            "chapter_sort=latest&page=3"
        );
        assert_eq!(substring_after("no-query", '?'), "no-query");
    }
}
