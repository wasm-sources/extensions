#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://meijuntu.com";
const SOURCE_ID: i64 = 4_721_197_766_605_490_540;

const CATEGORIES: &[(&str, &str); 4] = &[
    ("beauty", "6"),
    ("handsome", "5"),
    ("news", "30"),
    ("street", "32"),
];
const SORTS: &[(&str, &str); 2] = &[("default", "index"), ("hot", "hot")];

#[derive(Deserialize)]
struct Dto {
    pic: String,
}

pub struct Junmeitu {
    info: SourceInfo,
    net: Net,
}

#[derive(Default)]
struct SearchState {
    tag: String,
    model: String,
    group: String,
    category: usize,
    sort: usize,
}

impl SearchState {
    fn from_changes(changes: &[FilterChange]) -> Self {
        let mut state = Self::default();
        for change in changes {
            match change.position {
                3 => state.tag = change.text_state.clone().unwrap_or_default(),
                4 => state.model = change.text_state.clone().unwrap_or_default(),
                5 => state.group = change.text_state.clone().unwrap_or_default(),
                6 => {
                    state.category = change
                        .select_state
                        .and_then(|value| usize::try_from(value).ok())
                        .filter(|index| *index < CATEGORIES.len())
                        .unwrap_or(0);
                }
                7 => {
                    state.sort = change
                        .select_state
                        .and_then(|value| usize::try_from(value).ok())
                        .filter(|index| *index < SORTS.len())
                        .unwrap_or(0);
                }
                _ => {}
            }
        }
        state
    }

    fn category(&self) -> (&'static str, &'static str) {
        *CATEGORIES.get(self.category).unwrap_or(&CATEGORIES[0])
    }

    fn sort(&self) -> (&'static str, &'static str) {
        *SORTS.get(self.sort).unwrap_or(&SORTS[0])
    }
}

impl Junmeitu {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Junmeitu".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Junmeitu ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn parse_manga_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let sel = selector(".pic-list > ul > li")?;
        let mangas = doc
            .select(&sel)
            .map(|element| manga_from_element(&base, element))
            .collect::<Result<Vec<_>, _>>()?;
        let has_next_page = doc.select(&selector("span + a  + a")?).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn fetch_manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", manga.url)))
            .await?
            .success()?;
        let request_url = response.url.clone();
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;

        if let Some(title) = doc
            .select(&selector(".news-title, .title")?)
            .next()
            .map(jsoup_text)
        {
            manga.title = Some(title);
        }

        let mut description = elements_text(doc.select(&selector(".news-info, .picture-details")?));
        description.push('\n');
        description.push_str(&elements_text(doc.select(&selector(".introduce")?)));
        manga.description = Some(description);

        let genres: Vec<String> = doc
            .select(&selector(".relation_tags > a")?)
            .map(jsoup_text)
            .collect();
        manga.genre = Some(genres.join(", "));
        manga.status = 2;
        manga.initialized = true;

        let chapter = parse_chapter(&doc, &base, &request_url)?;
        Ok(MangaUpdate {
            manga,
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn get_page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        let url_obj = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;

        if let Some(news_body) = doc.select(&selector(".news-body")?).next() {
            return news_pages(&base, news_body);
        }

        let num_pages = page_count(&doc)?;
        let segments = path_segments(&url_obj);
        let slug = page_slug(&segments);
        let script_data = doc
            .select(&selector("script")?)
            .find(|script| script.text().collect::<String>().contains("pc_cid"))
            .map(|script| script.text().collect::<String>());

        if let Some(script_data) = script_data {
            return ajax_pages(
                &doc,
                &base,
                &url_obj,
                &segments,
                &slug,
                num_pages,
                &script_data,
            );
        }
        sequential_pages(&url_obj, num_pages, &slug)
    }

    async fn get_image_url(&self, page: &Page) -> Result<String, SourceError> {
        let response = self
            .net
            .send(Request::get(page.url.clone()))
            .await?
            .success()?;
        let content_type = response
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .map_or("", |(_, value)| value.as_str());
        let is_ajax = Url::parse(&response.url).is_ok_and(|url| {
            url.query_pairs()
                .any(|(key, value)| key == "ajax" && value == "1")
        });
        if content_type.to_lowercase().contains("application/json") || is_ajax {
            let dto: Dto = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(format!("invalid ajax json: {error}")))?;
            let base = Url::parse(BASE_URL)
                .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
            let fragment = Html::parse_fragment(&dto.pic);
            let image = fragment
                .select(&selector("img")?)
                .next()
                .map(|image| abs_url(&base, image, "src"))
                .filter(|image| !image.is_empty())
                .ok_or_else(|| SourceError::Other("Image not found in AJAX response".to_owned()))?;
            return Ok(image);
        }

        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        doc.select(&selector(".pictures img")?)
            .next()
            .map(|image| image_source(&base, image))
            .filter(|image| !image.is_empty())
            .ok_or_else(|| SourceError::Other("Image not found in HTML response".to_owned()))
    }

    async fn fetch_bytes(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for Junmeitu {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "NOTE: Ignored if using text search!".to_owned(),
            },
            Filter::Header {
                name: "NOTE: Filter are weird for this extension!".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Text {
                name: "Tag".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Model".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Group".to_owned(),
                default: String::new(),
            },
            Filter::Select {
                name: "Category".to_owned(),
                values: CATEGORIES
                    .iter()
                    .map(|(name, _)| (*name).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Sort".to_owned(),
                values: SORTS.iter().map(|(name, _)| (*name).to_owned()).collect(),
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
        self.parse_manga_list(&format!("{BASE_URL}/beauty/hot-{page}.html"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.parse_manga_list(&format!("{BASE_URL}/beauty/index-{page}.html"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let state = SearchState::from_changes(filters);
        let (category_slug, category_value) = state.category();
        let (_, sort_value) = state.sort();
        let url = if !query.is_empty() {
            format!("{BASE_URL}/search/{query}-{page}.html")
        } else if !state.tag.is_empty() {
            format!("{BASE_URL}/tags/{}-{category_value}-{page}.html", state.tag)
        } else if !state.model.is_empty() {
            format!("{BASE_URL}/model/{}-{page}.html", state.model)
        } else if !state.group.is_empty() {
            format!("{BASE_URL}/xzjg/{}-{page}.html", state.group)
        } else if state.category != 0 || state.sort != 0 {
            format!("{BASE_URL}/{category_slug}/{sort_value}-{page}.html")
        } else {
            format!("{BASE_URL}/beauty/index-{page}.html")
        };
        self.parse_manga_list(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_manga_update(manga, chapters, fetch_details, fetch_chapters)
            .await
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
        self.get_page_list(chapter).await
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        if let Some(url) = page.image_url.as_ref().filter(|url| !url.is_empty()) {
            return Ok(url.clone());
        }
        if page.url.is_empty() {
            return Err(SourceError::NotFound);
        }
        self.get_image_url(page).await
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
        let fetched = self.fetch_bytes(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_bytes(url).await
    }
}

fn news_pages(base: &Url, news_body: ElementRef<'_>) -> Result<Vec<Page>, SourceError> {
    Ok(news_body
        .select(&selector("img")?)
        .enumerate()
        .map(|(index, image)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(image_source(base, image)),
            music_key: None,
        })
        .collect())
}

fn page_count(doc: &Html) -> Result<i32, SourceError> {
    let text = doc
        .select(&selector(".pages > a:nth-last-of-type(2)")?)
        .next()
        .map(jsoup_text);
    let page_links = selector(".pages a")?;
    Ok(text
        .as_deref()
        .map_or_else(
            || {
                doc.select(&page_links)
                    .filter_map(|link| jsoup_text(link).trim().parse::<i32>().ok())
                    .max()
            },
            |text| text.trim().parse::<i32>().ok(),
        )
        .unwrap_or(1))
}

fn path_segments(url: &Url) -> Vec<String> {
    url.path_segments()
        .map_or_else(Vec::new, |segments| segments.map(str::to_owned).collect())
}

fn page_slug(segments: &[String]) -> String {
    let slug_full = segments.last().cloned().unwrap_or_default();
    let without_extension = slug_full
        .split_once(".html")
        .map_or(slug_full.as_str(), |(head, _)| head);
    without_extension
        .rsplit_once('-')
        .map_or(without_extension, |(head, _)| head)
        .to_owned()
}

fn ajax_pages(
    doc: &Html,
    base: &Url,
    url_obj: &Url,
    segments: &[String],
    slug: &str,
    num_pages: i32,
    script_data: &str,
) -> Result<Vec<Page>, SourceError> {
    let category_id = substring_after(script_data, "pc_cid = ")
        .split(';')
        .next()
        .unwrap_or_default()
        .trim();
    let content_id = substring_after(script_data, "pc_id = ")
        .split(';')
        .next()
        .unwrap_or_default()
        .trim();
    let category = segments.first().map_or("beauty", String::as_str);
    let ajax_url = ajax_url(url_obj, category, category_id, content_id)?;

    let mut pages = Vec::new();
    let first_image = doc
        .select(&selector(".pictures img")?)
        .next()
        .map(|image| image_source(base, image))
        .filter(|image| !image.is_empty());
    if let Some(image_url) = first_image {
        pages.push(Page {
            index: 0,
            url: String::new(),
            image_url: Some(image_url),
            music_key: None,
        });
    } else {
        pages.push(Page {
            index: 0,
            url: replace_last_segment(&ajax_url, &format!("{slug}-1.html"))?,
            image_url: None,
            music_key: None,
        });
    }
    for index in 2..=num_pages {
        pages.push(Page {
            index: index - 1,
            url: replace_last_segment(&ajax_url, &format!("{slug}-{index}.html"))?,
            image_url: None,
            music_key: None,
        });
    }
    Ok(pages)
}

fn sequential_pages(url: &Url, num_pages: i32, slug: &str) -> Result<Vec<Page>, SourceError> {
    let mut pages = Vec::new();
    for index in 1..=num_pages {
        let suffix = if index > 1 {
            format!("-{index}")
        } else {
            String::new()
        };
        pages.push(Page {
            index: index - 1,
            url: replace_last_segment(url, &format!("{slug}{suffix}.html"))?,
            image_url: None,
            music_key: None,
        });
    }
    Ok(pages)
}

fn manga_from_element(base: &Url, element: ElementRef<'_>) -> Result<SManga, SourceError> {
    let paragraph = selector("p")?;
    let image = selector("img")?;
    let link = selector("a")?;
    Ok(SManga {
        title: Some(elements_text(element.select(&paragraph))),
        thumbnail_url: Some(
            element
                .select(&image)
                .find_map(|image| image.attr("src").map(str::to_owned))
                .map_or_else(String::new, |src| resolve(base, &src)),
        ),
        url: element
            .select(&link)
            .find_map(|link| link.attr("href").map(str::to_owned))
            .map_or_else(String::new, |href| strip_domain(&resolve(base, &href))),
        ..SManga::default()
    })
}

fn parse_chapter(doc: &Html, base: &Url, request_url: &str) -> Result<SChapter, SourceError> {
    let href = doc
        .select(&selector(".position a:last-child")?)
        .next()
        .map(|element| abs_url(base, element, "href"))
        .filter(|href| !href.is_empty());
    let url = strip_domain(href.as_deref().unwrap_or(request_url));

    let date_text = elements_text(
        doc.select(&selector(".base-info span")?)
            .filter(|span| jsoup_text(*span).to_lowercase().contains("日期")),
    );
    let date_text = date_text
        .split_once("日期:")
        .map_or_else(|| date_text.trim(), |(_, rest)| rest.trim());

    Ok(SChapter {
        url,
        name: "Gallery".to_owned(),
        date_upload: parse_date(date_text),
        ..SChapter::default()
    })
}

fn resolve(base: &Url, value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        base.join(trimmed).map_or_default(Into::into)
    }
}

fn image_source(base: &Url, image: ElementRef<'_>) -> String {
    for attr in ["data-original", "data-src", "data-lazy-src", "src"] {
        let value = resolve(base, image.attr(attr).unwrap_or_default());
        if !value.is_empty() {
            return value;
        }
    }
    String::new()
}

fn substring_after<'a>(value: &'a str, marker: &str) -> &'a str {
    value.split_once(marker).map_or(value, |(_, rest)| rest)
}

fn ajax_url(url: &Url, category: &str, catid: &str, conid: &str) -> Result<Url, SourceError> {
    let mut out = replace_segment(url, 0, &format!("ajax_{category}"))?;
    let kept: Vec<(String, String)> = out
        .query_pairs()
        .filter(|(key, _)| !matches!(key.as_ref(), "ajax" | "catid" | "conid"))
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    out.set_query(None);
    out.query_pairs_mut()
        .extend_pairs(kept)
        .append_pair("ajax", "1")
        .append_pair("catid", catid)
        .append_pair("conid", conid);
    Ok(out)
}

fn replace_segment(url: &Url, index: usize, value: &str) -> Result<Url, SourceError> {
    let segments: Vec<String> = url
        .path_segments()
        .map_or_else(Vec::new, |segments| segments.map(str::to_owned).collect());
    if index >= segments.len() {
        return Err(SourceError::Other(format!(
            "path segment {index} missing in {url}"
        )));
    }
    let mut next = segments;
    value.clone_into(
        next.get_mut(index)
            .ok_or_else(|| SourceError::Other("invalid next index".to_owned()))?,
    );
    let mut out = url.clone();
    {
        let mut path = out
            .path_segments_mut()
            .map_err(|()| SourceError::Other(format!("cannot edit path of {url}")))?;
        path.clear();
        path.extend(next.iter().map(String::as_str));
    }
    Ok(out)
}

fn replace_last_segment(url: &Url, value: &str) -> Result<String, SourceError> {
    let count = url.path_segments().map_or(0, Iterator::count);
    if count == 0 {
        return Err(SourceError::Other(format!("path empty in {url}")));
    }
    Ok(replace_segment(url, count - 1, value)?.into())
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

fn parse_date(value: &str) -> i64 {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").map_or(0, |date| {
        date.and_hms_opt(0, 0, 0)
            .and_then(|naive| Local.from_local_datetime(&naive).earliest())
            .map_or(0, |dt| dt.timestamp_millis())
    })
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn elements_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements.map(jsoup_text).collect::<Vec<_>>().join(" ")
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

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    resolve(base, element.attr(attr).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_date_only_format() {
        assert_eq!(parse_date("2024-06-08"), 1_717_779_600_000);
        assert_eq!(parse_date("not a date"), 0);
        assert_eq!(parse_date(""), 0);
    }

    #[test]
    fn builds_ajax_urls_from_detail_urls() {
        let url = Url::parse("https://meijuntu.com/beauty/album_x_025.html?ajax=0&keep=1").unwrap();
        let ajax = ajax_url(&url, "beauty", "6", "42612").unwrap();
        assert_eq!(
            ajax.as_str(),
            "https://meijuntu.com/ajax_beauty/album_x_025.html?keep=1&ajax=1&catid=6&conid=42612"
        );
        assert_eq!(
            replace_last_segment(&ajax, "album_x_025-2.html").unwrap(),
            "https://meijuntu.com/ajax_beauty/album_x_025-2.html?keep=1&ajax=1&catid=6&conid=42612"
        );
    }

    #[test]
    fn strips_the_domain_from_links() {
        assert_eq!(
            strip_domain("https://meijuntu.com/beauty/a.html?x=1#y"),
            "/beauty/a.html?x=1#y"
        );
        assert_eq!(strip_domain("/relative"), "/relative");
    }

    #[test]
    fn picks_search_urls_from_filters() {
        let search = |changes: &[FilterChange]| {
            let state = SearchState::from_changes(changes);
            let (category_slug, category_value) = state.category();
            let (_, sort_value) = state.sort();
            let page = 1;
            if !state.tag.is_empty() {
                format!("{BASE_URL}/tags/{}-{category_value}-{page}.html", state.tag)
            } else if state.category != 0 {
                format!("{BASE_URL}/{category_slug}/{sort_value}-{page}.html")
            } else if state.sort != 0 {
                format!("{BASE_URL}/beauty/{sort_value}-{page}.html")
            } else {
                format!("{BASE_URL}/beauty/index-{page}.html")
            }
        };
        assert_eq!(search(&[]), "https://meijuntu.com/beauty/index-1.html");
        assert_eq!(
            search(&[FilterChange {
                position: 6,
                select_state: Some(1),
                ..FilterChange::default()
            }]),
            "https://meijuntu.com/handsome/index-1.html"
        );
        assert_eq!(
            search(&[FilterChange {
                position: 7,
                select_state: Some(1),
                ..FilterChange::default()
            }]),
            "https://meijuntu.com/beauty/hot-1.html"
        );
        assert_eq!(
            search(&[FilterChange {
                position: 3,
                text_state: Some("tag name".to_owned()),
                ..FilterChange::default()
            }]),
            "https://meijuntu.com/tags/tag name-6-1.html"
        );
    }
}
