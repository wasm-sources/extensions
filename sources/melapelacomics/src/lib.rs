#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://melapelacomics.com";
const SOURCE_ID: i64 = 7_735_812_434_824_910_750;
const NULL_POINTER: &str = "java.lang.NullPointerException: null";
const CATEGORIES: &[(&str, &str)] = &[
    ("Cartoons", "cartoons"),
    ("Comics porno 3D", "comics-porno-3d"),
    ("Eroticos", "eroticos"),
    ("Hentai", "hentai"),
    ("Incesto", "incesto"),
    ("Interraciales", "interraciales"),
    ("Otros estilos", "otros-estilos"),
];

static ITEM_SELECTOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("#loop-content .c-blog_item").ok());
static POST_LINK_SELECTOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".post-title a").ok());
static POST_THUMB_SELECTOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".c-blog__thumbnail img").ok());
static NEXT_SELECTOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("a.nextpostslink").ok());
static TITLE_SELECTOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".c-blog-post h2.item-title").ok());
static OG_SELECTOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("meta[property=\"og:image\"]").ok());
static GENRE_SELECTOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".c-blog-post .post-category a, .item-tags a[rel=tag]").ok());
static TIME_SELECTOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".c-blog-post time.published").ok());
static PAGE_IMG_SELECTOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".c-blog-post .entry-content_wrap img:not(.rel-thumb)").ok());

pub struct MelapelaComics {
    info: SourceInfo,
    net: Net,
}

impl MelapelaComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Melapela Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Melapela Comics ({})", lang.to_uppercase()),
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

    async fn get_post_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_document(url).await?;
        parse_post_list(&doc, &base)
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
impl Source for MelapelaComics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Categoría".to_owned(),
            values: std::iter::once("Todas")
                .chain(CATEGORIES.iter().map(|(label, _)| *label))
                .map(str::to_owned)
                .collect(),
            default: 0,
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
        let url = list_url(None, page)?;
        self.get_post_list(url.as_str()).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let category = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .filter(|state| *state > 0)
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|state| CATEGORIES.get(state - 1));
        let query = query.trim();
        if query.is_empty() {
            let path = category.map(|(_, slug)| format!("category/{slug}"));
            let url = list_url(path.as_deref(), page)?;
            return self.get_post_list(url.as_str()).await;
        }
        let mut url = list_url(None, page)?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("s", query);
            if let Some((_, slug)) = category {
                pairs.append_pair("category_name", slug);
            }
        }
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        if query_parameter(&response.url, "s").is_none() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        parse_post_list(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}{}", manga.url);
        let (doc, base) = self.get_document(&url).await?;
        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Chapter".to_owned(),
            date_upload: parse_instant(time_attribute(&doc)),
            memo: pages_memo(parse_pages(&doc, &base)?),
            ..SChapter::default()
        };
        let mut details = parse_details(&doc)?;
        details.url.clone_from(&manga.url);
        details.initialized = true;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let pages = if let Some(pages) = memo_pages(&chapter.memo) {
            pages?
        } else {
            let url = format!("{BASE_URL}{}", chapter.url);
            let (doc, base) = self.get_document(&url).await?;
            parse_pages(&doc, &base)?
        };
        Ok(pages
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

fn parse_post_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_selector = selector(&ITEM_SELECTOR)?;
    let link_selector = selector(&POST_LINK_SELECTOR)?;
    let thumb_selector = selector(&POST_THUMB_SELECTOR)?;
    let mut mangas = Vec::new();
    for item in doc.select(&item_selector) {
        let link = item
            .select(&link_selector)
            .next()
            .ok_or_else(|| SourceError::Other(NULL_POINTER.to_owned()))?;
        let href = abs_url(base, link, "href");
        mangas.push(SManga {
            url: strip_domain(&href),
            title: Some(jsoup_text(link)),
            thumbnail_url: item
                .select(&thumb_selector)
                .next()
                .and_then(|image| attr_abs(base, image, "data-src")),
            ..SManga::default()
        });
    }
    let has_next_page =
        selector(&NEXT_SELECTOR).is_ok_and(|next| doc.select(&next).next().is_some());
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_details(doc: &Html) -> Result<SManga, SourceError> {
    let title = doc
        .select(&selector(&TITLE_SELECTOR)?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other(NULL_POINTER.to_owned()))?;
    let thumbnail = doc
        .select(&selector(&OG_SELECTOR)?)
        .next()
        .and_then(|image| image.attr("content").map(str::trim))
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let mut seen = HashSet::new();
    let genre = doc
        .select(&selector(&GENRE_SELECTOR)?)
        .map(jsoup_text)
        .filter(|value| seen.insert(value.clone()))
        .collect::<Vec<_>>()
        .join(", ");
    let genre = (!genre.is_empty()).then_some(genre);
    Ok(SManga {
        title: Some(title),
        thumbnail_url: thumbnail,
        genre,
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        ..SManga::default()
    })
}

fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<String>, SourceError> {
    doc.select(&selector(&PAGE_IMG_SELECTOR)?)
        .map(|image| {
            let raw = abs_url(base, image, "src");
            let mut parsed =
                Url::parse(&raw).map_err(|error| SourceError::Other(error.to_string()))?;
            parsed
                .set_scheme("https")
                .map_err(|()| SourceError::Other(format!("invalid url {raw}")))?;
            Ok(parsed.to_string())
        })
        .collect()
}

fn pages_memo(pages: Vec<String>) -> Map<String, Value> {
    let mut memo = Map::new();
    memo.insert(
        "pages".to_owned(),
        Value::Array(pages.into_iter().map(Value::from).collect()),
    );
    memo
}

fn memo_pages(memo: &Map<String, Value>) -> Option<Result<Vec<String>, SourceError>> {
    memo.get("pages").and_then(Value::as_array).map(|pages| {
        pages
            .iter()
            .map(|page| {
                page.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| SourceError::Other(NULL_POINTER.to_owned()))
            })
            .collect()
    })
}

fn time_attribute(doc: &Html) -> Option<String> {
    let selector = TIME_SELECTOR.as_ref()?;
    doc.select(selector)
        .next()
        .and_then(|time| time.attr("datetime"))
        .map(str::to_owned)
}

fn parse_instant(raw: Option<String>) -> i64 {
    raw.and_then(|text| DateTime::parse_from_rfc3339(&text).ok())
        .map_or(0, |date| date.timestamp_millis())
}

fn list_url(path: Option<&str>, page: i32) -> Result<Url, SourceError> {
    let mut url = format!("{BASE_URL}/");
    if let Some(path) = path {
        url.push_str(path);
        url.push('/');
    }
    if page > 1 {
        let _formatted = write!(url, "page/{page}/");
    }
    Url::parse(&url).map_err(|error| SourceError::Other(error.to_string()))
}

fn query_parameter(raw_url: &str, key: &str) -> Option<String> {
    let url = Url::parse(raw_url).ok()?;
    url.query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
}

fn selector(cached: &LazyLock<Option<Selector>>) -> Result<Selector, SourceError> {
    cached
        .as_ref()
        .cloned()
        .ok_or_else(|| SourceError::Other("invalid selector".to_owned()))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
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

fn attr_abs(base: &Url, el: ElementRef<'_>, attr: &str) -> Option<String> {
    let value = abs_url(base, el, attr);
    (!value.is_empty()).then_some(value)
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
    fn list_urls_follow_the_page_paths() {
        assert_eq!(
            list_url(None, 1).map(|url| url.to_string()).ok(),
            Some("https://melapelacomics.com/".to_owned())
        );
        assert_eq!(
            list_url(None, 2).map(|url| url.to_string()).ok(),
            Some("https://melapelacomics.com/page/2/".to_owned())
        );
        assert_eq!(
            list_url(Some("category/hentai"), 1)
                .map(|url| url.to_string())
                .ok(),
            Some("https://melapelacomics.com/category/hentai/".to_owned())
        );
        assert_eq!(
            list_url(Some("category/hentai"), 3)
                .map(|url| url.to_string())
                .ok(),
            Some("https://melapelacomics.com/category/hentai/page/3/".to_owned())
        );
    }

    #[test]
    fn search_urls_carry_the_query_and_category() {
        let mut url = list_url(None, 2).unwrap();
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("s", "a b");
            pairs.append_pair("category_name", "hentai");
        }
        assert_eq!(
            url.to_string(),
            "https://melapelacomics.com/page/2/?s=a+b&category_name=hentai"
        );
    }

    #[test]
    fn instant_dates_keep_their_offsets() {
        assert_eq!(
            parse_instant(Some("2024-01-15T12:00:00+01:00".to_owned())),
            1_705_316_400_000
        );
        assert_eq!(parse_instant(Some("1970-01-01T00:00:00Z".to_owned())), 0);
        assert_eq!(parse_instant(None), 0);
        assert_eq!(parse_instant(Some("6 diciembre, 2026".to_owned())), 0);
    }

    #[test]
    fn strip_domain_keeps_paths_and_queries() {
        assert_eq!(
            strip_domain("https://melapelacomics.com/x/y/?q=1"),
            "/x/y/?q=1"
        );
        assert_eq!(strip_domain("not a url"), "not a url");
    }

    #[test]
    fn memo_pages_read_arrays_of_strings() {
        let mut memo = Map::new();
        memo.insert("pages".to_owned(), serde_json::json!(["a", "b"]));
        let pages = memo_pages(&memo).and_then(Result::ok);
        assert_eq!(pages, Some(vec!["a".to_owned(), "b".to_owned()]));
        assert!(memo_pages(&Map::new()).is_none());
    }
}
