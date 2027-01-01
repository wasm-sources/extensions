use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{NaiveDateTime, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.177pica.com";
const SOURCE_ID: i64 = 4_420_888_243_278_089_080;
const STATUS_COMPLETED: i32 = 2;

const CATEGORIES: &[(i32, &str, &str)] = &[
    (30, "中文成人H漫畫", "html/category/tt"),
    (24, "日文成人H漫畫", "html/category/jj"),
    (32, "全彩CG", "html/category/cg"),
    (36, "全彩CG(中文全彩)", "html/category/cg/cg-cn"),
    (37, "全彩CG(日文全彩)", "html/category/cg/cg-jp"),
    (35, "全彩CG(純圖無字)", "html/category/cg/cg-no"),
];

static POST_ID: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"/(\d+)\.html").ok());

pub struct YiqiqiManhua {
    info: SourceInfo,
    net: Net,
}

impl YiqiqiManhua {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "177漫畫".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("177漫畫 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?;
        let response = response.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse json: {error}")))
    }

    fn rest_url(route: &str) -> String {
        format!("{BASE_URL}/?rest_route={}", encode_query_component(route))
    }

    fn list_url(path: &str, page: i32) -> String {
        let mut url = format!("{BASE_URL}/");
        if !path.is_empty() {
            url.push_str(path.trim_matches('/'));
            url.push('/');
        }
        if page > 1 {
            let _formatted = write!(url, "page/{page}/");
        }
        url
    }

    fn post_url(id: &str) -> String {
        format!("{BASE_URL}/?p={}", encode_query_component(id))
    }

    fn post_query(id: &str) -> String {
        format!(
            "{}&_fields={}",
            Self::rest_url(&format!("/wp/v2/posts/{id}")),
            encode_query_component("title,date_gmt,categories,content")
        )
    }

    async fn get_post(&self, id: &str) -> Result<Post, SourceError> {
        self.get_json(&Self::post_query(id)).await
    }

    async fn get_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let articles = selector("#main article")?;
        let title_selector = selector(".entry-title a")?;
        let image_selector = selector(".gp-grid-cover img")?;
        let next = selector("a.next.page-numbers")?;
        let mangas = doc
            .select(&articles)
            .map(|article| {
                let link = article
                    .select(&title_selector)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing list title".to_owned()))?;
                let image = article.select(&image_selector).next();
                post_manga(link, image, &base)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next).next().is_some(),
        })
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn is_html_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\r' | '\n' | '\u{c}' | '\u{a0}')
}

fn is_invisible(ch: char) -> bool {
    matches!(ch, '\u{ad}' | '\u{200b}' | '\u{feff}')
}

fn normalize_text(text: &str) -> String {
    let visible: String = text.chars().filter(|ch| !is_invisible(*ch)).collect();
    visible
        .split(is_html_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_block(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "caption"
            | "dd"
            | "details"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "tbody"
            | "td"
            | "th"
            | "thead"
            | "tfoot"
            | "tr"
            | "ul"
    )
}

fn append_text(element: ElementRef<'_>, text: &mut String) {
    for node in element.children() {
        match node.value() {
            Node::Text(node) => text.push_str(&node.text),
            Node::Element(tag) if !matches!(tag.name(), "script" | "style") => {
                let block = is_block(tag.name()) || tag.name() == "br";
                if block {
                    text.push(' ');
                }
                if let Some(child) = ElementRef::wrap(node) {
                    append_text(child, text);
                }
                if block {
                    text.push(' ');
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(element, &mut raw);
    normalize_text(&raw)
}

fn encode_query_component(input: &str) -> String {
    input.bytes().fold(String::new(), |mut out, byte| {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
        out
    })
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn unescape_entities(raw: &str) -> String {
    let doc = Html::parse_fragment(&format!("<span>{raw}</span>"));
    let Ok(span) = Selector::parse("span") else {
        return raw.to_owned();
    };
    doc.root_element()
        .select(&span)
        .next()
        .map_or_else(|| raw.to_owned(), |element| element.text().collect())
}

fn post_id(href: &str) -> Option<String> {
    POST_ID
        .as_ref()?
        .captures(href)?
        .get(1)
        .map(|group| group.as_str().to_owned())
}

fn secure_thumbnail(image: ElementRef<'_>, base: &Url) -> Option<String> {
    let raw = abs_url(base, image, "src");
    let parsed = Url::parse(&raw).ok()?;
    let src = parsed
        .query_pairs()
        .find(|(key, _)| key == "src")
        .map_or_else(|| parsed.to_string(), |(_, value)| value.into_owned());
    let mut url = Url::parse(&src).ok()?;
    url.set_scheme("https").ok()?;
    Some(url.into())
}

fn post_manga(
    link: ElementRef<'_>,
    image: Option<ElementRef<'_>>,
    base: &Url,
) -> Result<SManga, SourceError> {
    let href = abs_url(base, link, "href");
    let id =
        post_id(&href).ok_or_else(|| SourceError::Other(format!("unexpected post url {href}")))?;
    Ok(SManga {
        url: id,
        title: Some(jsoup_text(link)),
        thumbnail_url: image.and_then(|image| secure_thumbnail(image, base)),
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    })
}

fn category_names(categories: &[i32]) -> Option<String> {
    let names: Vec<&str> = categories
        .iter()
        .filter_map(|id| {
            CATEGORIES
                .iter()
                .find(|(category_id, _, _)| category_id == id)
                .map(|(_, name, _)| *name)
        })
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

#[derive(Deserialize)]
struct PostLink {
    link: String,
}

#[derive(Deserialize)]
struct Rendered {
    rendered: String,
}

#[derive(Deserialize)]
struct Post {
    title: Rendered,
    date_gmt: String,
    categories: Vec<i32>,
    content: Rendered,
}

fn image_urls(rendered: &str, base: &Url) -> Result<Vec<String>, SourceError> {
    let fragment = Html::parse_fragment(rendered);
    let images = selector("img[src]")?;
    let mut urls = Vec::new();
    for image in fragment.select(&images) {
        let raw = abs_url(base, image, "src");
        let Ok(mut url) = Url::parse(&raw) else {
            continue;
        };
        if url.set_scheme("https").is_err() {
            continue;
        }
        urls.push(url.into());
    }
    Ok(urls)
}

fn parse_local_date(raw: &str) -> i64 {
    NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S"))
        .map_or(0, |date| Utc.from_utc_datetime(&date).timestamp_millis())
}

fn parse_iso_local_date(raw: &str) -> i64 {
    parse_local_date(raw.trim())
}

fn post_manga_from_post(post: &Post, manga: &SManga, base: &Url) -> Result<SManga, SourceError> {
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(unescape_entities(&post.title.rendered)),
        thumbnail_url: image_urls(&post.content.rendered, base)?.into_iter().next(),
        genre: category_names(&post.categories),
        status: STATUS_COMPLETED,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        ..SManga::default()
    })
}

fn chapter_from_post(post: &Post, id: &str) -> SChapter {
    SChapter {
        url: id.to_owned(),
        name: "Ch. 1".to_owned(),
        date_upload: parse_iso_local_date(&post.date_gmt),
        ..SChapter::default()
    }
}

#[async_trait]
impl Source for YiqiqiManhua {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "分類".to_owned(),
            values: std::iter::once("全部".to_owned())
                .chain(CATEGORIES.iter().map(|(_, name, _)| (*name).to_owned()))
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}&per_page=1&_fields=link", Self::rest_url("/wp/v2/posts"));
        let posts: Vec<PostLink> = self.get_json(&url).await?;
        let newest = posts
            .into_iter()
            .next()
            .ok_or_else(|| SourceError::Other("no newest post".to_owned()))?;
        let (doc, base) = self.get_doc(&newest.link).await?;
        let items = selector("#hot_post_widget li")?;
        let title_selector = selector(".new-title a")?;
        let image_selector = selector("img")?;
        let mangas = doc
            .select(&items)
            .map(|item| {
                let link = item
                    .select(&title_selector)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing popular title".to_owned()))?;
                let image = item.select(&image_selector).next();
                post_manga(link, image, &base)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_list(&Self::list_url("", page)).await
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
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|state| state.checked_sub(1))
            .and_then(|index| CATEGORIES.get(index));
        let url = if query.trim().is_empty() {
            Self::list_url(category.map_or("", |(_, _, path)| *path), page)
        } else {
            let mut url = format!(
                "{}?s={}",
                Self::list_url("", page),
                encode_query_component(query.trim())
            );
            if let Some((id, _, _)) = category {
                let _formatted = write!(url, "&cat={id}");
            }
            url
        };
        self.get_list(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let post = self.get_post(&manga.url).await?;
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        Ok(MangaUpdate {
            manga: post_manga_from_post(&post, &manga, &base)?,
            chapters: vec![chapter_from_post(&post, &manga.url)],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| Self::post_url(&manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::post_url(&chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let post = self.get_post(&chapter.url).await?;
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        Ok(image_urls(&post.content.rendered, &base)?
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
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
    fn post_urls_are_query_links() {
        assert_eq!(
            YiqiqiManhua::post_url("8842721"),
            "https://www.177pica.com/?p=8842721"
        );
    }

    #[test]
    fn list_urls_carry_the_page_path() {
        assert_eq!(YiqiqiManhua::list_url("", 1), "https://www.177pica.com/");
        assert_eq!(
            YiqiqiManhua::list_url("", 2),
            "https://www.177pica.com/page/2/"
        );
        assert_eq!(
            YiqiqiManhua::list_url("html/category/cg/cg-jp", 1),
            "https://www.177pica.com/html/category/cg/cg-jp/"
        );
    }

    #[test]
    fn rest_urls_escape_the_route() {
        assert_eq!(
            YiqiqiManhua::rest_url("/wp/v2/posts"),
            "https://www.177pica.com/?rest_route=%2Fwp%2Fv2%2Fposts"
        );
    }

    #[test]
    fn post_ids_come_from_the_html_path() {
        assert_eq!(
            post_id("https://www.177pica.com/html/2026/12/8842721.html").as_deref(),
            Some("8842721")
        );
        assert_eq!(post_id("https://www.177pica.com/"), None);
    }

    #[test]
    fn local_dates_are_utc() {
        assert_eq!(
            parse_iso_local_date("2026-12-04T02:23:46"),
            1_796_351_026_000
        );
        assert_eq!(
            parse_iso_local_date("2026-12-04T02:23:46.500"),
            1_796_351_026_500
        );
        assert_eq!(parse_iso_local_date("nope"), 0);
    }

    #[test]
    fn categories_are_joined() {
        assert_eq!(category_names(&[37]).as_deref(), Some("全彩CG(日文全彩)"));
        assert_eq!(category_names(&[999]), None);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
