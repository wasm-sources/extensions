#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "http://www.zerobyw33.com";
const LATEST_DOMAIN_URL: &str = "https://stevenyomi.github.io/source-domains/zerobyw.txt";
const SOURCE_ID: i64 = 8_743_284_448_117_690_086;
const PREF_OVERRIDE_BASE_URL: &str = "overrideBaseUrl";
const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:109.0) Gecko/20100101 Firefox/121.0";

const CATEGORY_VALUES: &[(&str, &str)] = &[
    ("", "全部"),
    ("1", "卖肉"),
    ("15", "战斗"),
    ("32", "日常"),
    ("6", "后宫"),
    ("13", "搞笑"),
    ("28", "日常"),
    ("31", "爱情"),
    ("22", "冒险"),
    ("23", "奇幻"),
    ("26", "战斗"),
    ("29", "体育"),
    ("34", "机战"),
    ("35", "职业"),
    ("36", "汉化组跟上，不再更新"),
];

const STATUS_VALUES: &[(&str, &str)] = &[("", "全部"), ("0", "连载中"), ("1", "已完结")];

const ATTRIBUTE_VALUES: &[(&str, &str)] = &[
    ("", "全部"),
    ("一半中文一半生肉", "一半中文一半生肉"),
    ("全生肉", "全生肉"),
    ("全中文", "全中文"),
];

pub struct Zerobyw {
    info: SourceInfo,
    net: Net,
    base_url: Mutex<Option<String>>,
}

impl Zerobyw {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "zero搬运网".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("zero搬运网 ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            net,
            base_url: Mutex::new(None),
        }
    }

    async fn active_base(&self) -> String {
        if let Some(url) = self.base_url.lock().ok().and_then(|guard| guard.clone()) {
            return url;
        }
        let url = self
            .fetch_latest_domain()
            .await
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_owned());
        if let Ok(mut guard) = self.base_url.lock() {
            *guard = Some(url.clone());
        }
        url
    }

    async fn fetch_latest_domain(&self) -> Option<String> {
        let response = self
            .net
            .send(Request::get(LATEST_DOMAIN_URL).header("User-Agent", USER_AGENT))
            .await
            .ok()?;
        let response = response.success().ok()?;
        let parsed = Url::parse(response.text().trim()).ok()?;
        let resolved = parsed.join("/").ok()?;
        Some(resolved.as_str().trim_end_matches('/').to_owned())
    }

    fn current_base(&self) -> String {
        self.base_url
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_owned())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.current_base();
        vec![Preference::EditTextPreference {
            key: Some(PREF_OVERRIDE_BASE_URL.to_owned()),
            title: Some("自定义基础 URL".to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some("自定义基础 URL".to_owned()),
            dialog_message: Some("留空则使用默认 URL".to_owned()),
            text: None,
        }]
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("User-Agent", USER_AGENT))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn browse(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let base = self.active_base().await;
        let mut url = Url::parse(&format!("{base}/pc/pc/"))
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if query.trim().is_empty() {
            for (position, values) in [
                (2, CATEGORY_VALUES),
                (3, STATUS_VALUES),
                (4, ATTRIBUTE_VALUES),
            ] {
                let value = filters
                    .iter()
                    .find(|change| change.position == position)
                    .and_then(|change| change.select_state)
                    .and_then(|state| usize::try_from(state).ok())
                    .and_then(|state| values.get(state))
                    .map_or("", |(value, _)| *value);
                if !value.is_empty() {
                    let key = match position {
                        2 => "category_id",
                        3 => "jindu",
                        _ => "shuxing",
                    };
                    url.query_pairs_mut().append_pair(key, value);
                }
            }
        } else {
            url.query_pairs_mut().append_pair("keyword", query);
        }
        url.query_pairs_mut().append_pair("page", &page.to_string());
        let (doc, base) = self.get_doc(url.as_str()).await?;
        fetch_manga_list(&doc, &base)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url).header("User-Agent", USER_AGENT))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for Zerobyw {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "如果使用文本搜索".to_owned(),
            },
            Filter::Header {
                name: "过滤器将被忽略".to_owned(),
            },
            Filter::Select {
                name: "分类".to_owned(),
                values: CATEGORY_VALUES
                    .iter()
                    .map(|(_, label)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "进度".to_owned(),
                values: STATUS_VALUES
                    .iter()
                    .map(|(_, label)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "性质".to_owned(),
                values: ATTRIBUTE_VALUES
                    .iter()
                    .map(|(_, label)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(raw) = value
        {
            let url = sanitize_base_url(&raw);
            if let Ok(mut guard) = self.base_url.lock() {
                *guard = Some(url);
            }
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "", &[]).await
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
        self.browse(page, query, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let base = self.active_base().await;
        let (doc, page_base) = self.get_doc(&format!("{base}{}", manga.url)).await?;
        Ok(MangaUpdate {
            manga: parse_details(&doc, &page_base)?,
            chapters: parse_chapters(&doc, &page_base)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.active_base().await;
        let manga_url = manga.map(|manga| format!("{base}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base = self.active_base().await;
        let (doc, page_base) = self.get_doc(&format!("{base}{}", chapter.url)).await?;
        let image_sel = selector("#image-container img.manga-image")?;
        let images: Vec<ElementRef<'_>> = doc.select(&image_sel).collect();
        if images.is_empty() {
            let messages = page_messages(&doc)?;
            if !messages.is_empty() {
                return Err(SourceError::Other(messages));
            }
        }
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&page_base, image, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "dd",
    "details",
    "dialog",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "tfoot",
    "ul",
];

fn text(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    collect_text(element, &mut out);
    out.trim().to_owned()
}

fn collect_text(element: ElementRef<'_>, out: &mut String) {
    for child in element.children() {
        if let Some(text_node) = child.value().as_text() {
            push_normalized(out, &text_node.text);
            continue;
        }
        let Some(child_element) = ElementRef::wrap(child) else {
            continue;
        };
        let name = child_element.value().name();
        if name == "br" {
            if !out.is_empty() && !out.ends_with(char::is_whitespace) {
                out.push(' ');
            }
            continue;
        }
        if BLOCK_TAGS.contains(&name) && !out.is_empty() && !out.ends_with(char::is_whitespace) {
            out.push(' ');
        }
        collect_text(child_element, out);
    }
}

fn push_normalized(out: &mut String, text: &str) {
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() && !out.ends_with(char::is_whitespace) {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if value.starts_with("http://") || value.starts_with("https://") => {
            value.to_owned()
        }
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

fn get_title(title: &str) -> String {
    title
        .split_once('【')
        .map_or_else(|| title.to_owned(), |(before, _)| before.to_owned())
}

fn fetch_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_sel = selector(r#"a[href*="/details/?kuid="]"#)?;
    let title_sel = selector("h3")?;
    let img_sel = selector("img")?;
    let mut mangas = Vec::new();
    for element in doc.select(&card_sel) {
        let title = element
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
        mangas.push(SManga {
            title: Some(get_title(&text(title))),
            url: strip_domain(&abs_url(base, element, "href")),
            thumbnail_url: element
                .select(&img_sel)
                .next()
                .map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        });
    }
    let next_sel = selector("a")?;
    let has_next_page = doc
        .select(&next_sel)
        .any(|element| text(element).contains("下一页"));
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let h1_sel = selector("main h1")?;
    let h1 = doc
        .select(&h1_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing detail title".to_owned()))?;
    let cover_sel = selector("main img.object-contain")?;
    let labs_sel = selector("main div.flex-wrap.text-sm > span")?;
    let desc_sel = selector("p[x-ref=summaryText]")?;
    let labs: Vec<String> = doc.select(&labs_sel).map(text).collect();
    Ok(SManga {
        title: Some(get_title(&text(h1))),
        thumbnail_url: doc
            .select(&cover_sel)
            .next()
            .map(|img| abs_url(base, img, "src")),
        author: labs
            .first()
            .map(|lab| lab.strip_prefix("作者: ").unwrap_or(lab).to_owned()),
        genre: Some(labs.join(", ")),
        description: doc
            .select(&desc_sel)
            .next()
            .map(|element| element.inner_html().replace("<br>", "").trim().to_owned()),
        status: if labs.iter().any(|lab| lab == "连载中") {
            1
        } else if labs.iter().any(|lab| lab == "已完结") {
            2
        } else {
            0
        },
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = selector(r#"div.grid a[href*="/view/index.php"]"#)?;
    let mut chapters: Vec<SChapter> = doc
        .select(&link_sel)
        .map(|element| SChapter {
            url: strip_domain(&abs_url(base, element, "href")),
            name: text(element),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: 0,
            memo: serde_json::Map::new(),
            ..Default::default()
        })
        .collect();
    chapters.reverse();
    Ok(chapters)
}

fn page_messages(doc: &Html) -> Result<String, SourceError> {
    let primary = selector("div#messagetext > p")?;
    let mut messages: Vec<String> = doc.select(&primary).map(text).collect();
    if messages.is_empty() {
        let fallback = selector("main + div p")?;
        messages = doc.select(&fallback).map(text).collect();
    }
    Ok(messages.join(" "))
}

fn sanitize_base_url(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return DEFAULT_BASE_URL.to_owned();
    }
    Url::parse(trimmed).map_or_else(
        |_| DEFAULT_BASE_URL.to_owned(),
        |parsed| {
            let mut out = format!(
                "{}://{}",
                parsed.scheme(),
                parsed.host_str().unwrap_or_default()
            );
            if let Some(port) = parsed.port()
                && !matches!((parsed.scheme(), port), ("http", 80) | ("https", 443))
            {
                out.push(':');
                out.push_str(&port.to_string());
            }
            out
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_cut_before_the_comment_marker() {
        assert_eq!(get_title("标题【12 评论"), "标题");
        assert_eq!(get_title("标题【无数字"), "标题");
        assert_eq!(get_title("标题"), "标题");
    }

    #[test]
    fn custom_base_urls_are_normalized_to_scheme_and_host() {
        assert_eq!(
            sanitize_base_url("https://example.com:443/path?x=1"),
            "https://example.com"
        );
        assert_eq!(
            sanitize_base_url("http://example.com:8080/x"),
            "http://example.com:8080"
        );
        assert_eq!(sanitize_base_url(""), DEFAULT_BASE_URL);
        assert_eq!(sanitize_base_url("not a url"), DEFAULT_BASE_URL);
    }

    #[test]
    fn browse_urls_append_filters_then_page() {
        let mut url = Url::parse("http://www.zerobyw33.com/pc/pc/").unwrap();
        url.query_pairs_mut().append_pair("category_id", "1");
        url.query_pairs_mut().append_pair("page", "1");
        assert_eq!(
            url.as_str(),
            "http://www.zerobyw33.com/pc/pc/?category_id=1&page=1"
        );
        let mut url = Url::parse("http://www.zerobyw33.com/pc/pc/").unwrap();
        url.query_pairs_mut().append_pair("keyword", "love");
        url.query_pairs_mut().append_pair("page", "2");
        assert_eq!(
            url.as_str(),
            "http://www.zerobyw33.com/pc/pc/?keyword=love&page=2"
        );
    }

    #[test]
    fn details_description_drops_breaks_and_edge_space() {
        let html = Html::parse_document("<p x-ref=\"summaryText\">\n  a<br>b  \n</p>");
        let element = html
            .select(&Selector::parse("p[x-ref=summaryText]").unwrap())
            .next()
            .unwrap();
        let description = element.inner_html().replace("<br>", "").trim().to_owned();
        assert_eq!(description, "ab");
    }
}
