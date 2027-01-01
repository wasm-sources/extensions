mod tables;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::tables::{CATEGORIES, TAGS};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://kingcomix.com";
const SOURCE_ID: i64 = 8_953_466_777_316_975_228;
const STATUS_COMPLETED: i32 = 2;

pub struct KingComiX {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl KingComiX {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "KingComiX".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("KingComiX ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response: Response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    fn popular_url(page: i32) -> String {
        if page > 1 {
            format!("{BASE_URL}/page/{page}/")
        } else {
            format!("{BASE_URL}/")
        }
    }

    fn search_url(page: i32, query: &str, changes: &[FilterChange]) -> Result<String, SourceError> {
        let mut url = BASE_URL.to_owned();
        if query.trim().is_empty() {
            let category = select_part(changes, 4, CATEGORIES);
            let tag = select_part(changes, 5, TAGS);
            if !category.is_empty() {
                url.push_str("/category/");
                url.push_str(&category);
            } else if !tag.is_empty() {
                url.push_str("/tag/");
                url.push_str(&tag);
            }
        }
        if page > 1 {
            url.push_str("/page/");
            url.push_str(&page.to_string());
        }
        if !query.trim().is_empty() {
            url.push('/');
            let url = Url::parse(&url)
                .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
            let mut url = url;
            url.query_pairs_mut().append_pair("s", query);
            return Ok(url.to_string());
        }
        url.push('/');
        Ok(url)
    }

    fn parse_filtered_manga(doc: &Html, base: &Url, page: i32) -> MangasPage {
        let root = doc.root_element();
        let mangas = select_all(root, "div.entry, article.thumb-block")
            .into_iter()
            .filter_map(|element| {
                let anchor = select_first(element, "h2.information a, a[title]")?;
                let text = jsoup_text(anchor);
                let title = if text.is_empty() {
                    anchor.attr("title").unwrap_or_default().to_owned()
                } else {
                    text
                };
                let url = absolute(anchor.attr("href").unwrap_or_default(), base)?;
                let thumbnail_url = select_first(element, "img").and_then(|img| {
                    let data_src = absolute(img.attr("data-src").unwrap_or_default(), base);
                    data_src.or_else(|| absolute(img.attr("src").unwrap_or_default(), base))
                });
                Some(SManga {
                    url: strip_domain(&url),
                    title: Some(title),
                    thumbnail_url,
                    ..SManga::default()
                })
            })
            .collect();
        let has_next_page = select_all(root, ".pagination a")
            .into_iter()
            .filter_map(|link| jsoup_text(link).parse::<i32>().ok())
            .any(|number| number > page);
        MangasPage {
            mangas,
            has_next_page,
        }
    }

    fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
        let title = select_first(doc.root_element(), "h1.singleTitle-h1, h1.widget-title")
            .map(jsoup_text)
            .filter(|title| !title.is_empty())
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let author = select_first(doc.root_element(), "meta[name=author]")
            .and_then(|meta| meta.attr("content"))
            .map(str::to_owned);
        let tags: Vec<String> = select_all(doc.root_element(), ".caTotal .tagsPost a.taxLink")
            .into_iter()
            .map(jsoup_text)
            .collect();
        let thumbnail_url = select_first(doc.root_element(), r#"meta[property="og:image"]"#)
            .and_then(|meta| meta.attr("content"))
            .map(str::to_owned)
            .or_else(|| {
                select_first(doc.root_element(), ".entry-content img")
                    .and_then(|img| absolute(img.attr("src").unwrap_or_default(), base))
            });
        Ok(SManga {
            url: String::new(),
            title: Some(title),
            thumbnail_url,
            author,
            genre: Some(tags.join(", ")),
            status: STATUS_COMPLETED,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            ..SManga::default()
        })
    }

    fn parse_chapters(doc: &Html, url: &str) -> Vec<SChapter> {
        let date_upload = select_first(
            doc.root_element(),
            r#"meta[property="article:published_time"]"#,
        )
        .and_then(|meta| meta.attr("content"))
        .and_then(|content| chrono::DateTime::parse_from_rfc3339(content).ok())
        .map_or(0, |date| date.timestamp_millis());
        vec![SChapter {
            url: strip_domain(url),
            name: "Chapter".to_owned(),
            date_upload,
            ..SChapter::default()
        }]
    }
}

fn select_first<'a>(root: ElementRef<'a>, css: &str) -> Option<ElementRef<'a>> {
    let selector = Selector::parse(css).ok()?;
    root.select(&selector).next()
}

fn select_all<'a>(root: ElementRef<'a>, css: &str) -> Vec<ElementRef<'a>> {
    let Ok(selector) = Selector::parse(css) else {
        return Vec::new();
    };
    root.select(&selector).collect()
}

#[must_use]
pub fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    for text in element.text() {
        out.push_str(text);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn absolute(value: &str, base: &Url) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if value.starts_with("http://") || value.starts_with("https://") {
        return Some(value.to_owned());
    }
    if let Some(rest) = value.strip_prefix("//") {
        return Some(format!("{}://{rest}", base.scheme()));
    }
    if value.starts_with('/') {
        let host = base.host_str()?;
        return Some(format!("{}://{host}{value}", base.scheme()));
    }
    base.join(value).ok().map(|url| url.to_string())
}

fn strip_domain(url: &str) -> String {
    Url::parse(url).map_or_else(
        |_| url.to_owned(),
        |url| {
            let mut path = url.path().to_owned();
            if let Some(query) = url.query() {
                path.push('?');
                path.push_str(query);
            }
            path
        },
    )
}

fn select_part(changes: &[FilterChange], position: i32, options: &[(&str, &str)]) -> String {
    let index = changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|index| *index < options.len())
        .unwrap_or(0);
    options
        .get(index)
        .map_or(String::new(), |(_, value)| (*value).to_owned())
}

#[async_trait]
impl Source for KingComiX {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Text search ignores filters.".to_owned(),
            },
            Filter::Header {
                name: "Select EITHER a Category OR a Tag.".to_owned(),
            },
            Filter::Header {
                name: "If both are selected, Category takes priority.".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Category".to_owned(),
                values: CATEGORIES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Tag".to_owned(),
                values: TAGS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
        ])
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
        let (doc, base) = self.get_document(Self::popular_url(page)).await?;
        Ok(Self::parse_filtered_manga(&doc, &base, page))
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_document(Self::search_url(page, query, changes)?)
            .await?;
        Ok(Self::parse_filtered_manga(&doc, &base, page))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}{}", manga.url);
        let (doc, base) = self.get_document(url.clone()).await?;
        let mut details = Self::parse_details(&doc, &base)?;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: Self::parse_chapters(&doc, &url),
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
        let (doc, base) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        Ok(select_all(doc.root_element(), ".entry-content img")
            .into_iter()
            .enumerate()
            .map(|(index, img)| {
                let data_src = absolute(img.attr("data-src").unwrap_or_default(), &base);
                let url = data_src
                    .or_else(|| absolute(img.attr("src").unwrap_or_default(), &base))
                    .unwrap_or_default();
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(url),
                    music_key: None,
                }
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    fn builds_the_listing_urls() {
        assert_eq!(KingComiX::popular_url(1), "https://kingcomix.com/");
        assert_eq!(KingComiX::popular_url(2), "https://kingcomix.com/page/2/");
        assert_eq!(
            KingComiX::search_url(2, "love", &[]).ok().as_deref(),
            Some("https://kingcomix.com/page/2/?s=love")
        );
    }

    #[test]
    fn prefers_the_category_over_the_tag() {
        let category = FilterChange {
            position: 4,
            select_state: Some(1),
            ..FilterChange::default()
        };
        let tag = FilterChange {
            position: 5,
            select_state: Some(1),
            ..FilterChange::default()
        };
        assert_eq!(
            KingComiX::search_url(1, "", &[category, tag.clone()])
                .ok()
                .as_deref(),
            Some("https://kingcomix.com/category/3d-porn-comics-xxx/")
        );
        assert_eq!(
            KingComiX::search_url(1, "", &[tag]).ok().as_deref(),
            Some("https://kingcomix.com/tag/aarokira/")
        );
    }

    #[test]
    fn normalizes_jsoup_style_text() {
        let doc = Html::parse_document("<div id=x>  a \n b  </div>");
        let element = select_first(doc.root_element(), "#x").expect("element");
        assert_eq!(jsoup_text(element), "a b");
    }

    #[test]
    fn strips_the_domain_from_absolute_urls() {
        assert_eq!(
            strip_domain("https://kingcomix.com/scott-pilgrim/"),
            "/scott-pilgrim/"
        );
        assert_eq!(strip_domain("https://kingcomix.com/a/?s=x"), "/a/?s=x");
    }
}
