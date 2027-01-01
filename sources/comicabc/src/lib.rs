mod html;
mod s2t;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Html;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, jsoup_text, parse_selector, strip_domain};
use crate::s2t::to_traditional;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.8comic.com";
const CHAPTERS_BASE_URL: &str = "https://articles.onemoreplace.tw";
const SOURCE_ID: i64 = 8_110_122_805_257_580_230;
const UNKNOWN_STATUS: i32 = 0;
const ONGOING_STATUS: i32 = 1;
const COMPLETED_STATUS: i32 = 2;
const MISSING_SCRIPT_ERROR: &str = "无法找到包含图片数据的脚本";
const MISSING_LOGIC_ERROR: &str = "无法捕获URL生成逻辑";

const J_JS_FUNCTIONS: &str = r#"function lc(l){if(l.length!=2)return l;var az="abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";var a=l.substring(0,1);var b=l.substring(1,2);if(a=="Z")return 8000+az.indexOf(b);else return az.indexOf(a)*52+az.indexOf(b)}
function su(a,b,c){var e=(a+'').substring(b,b+c);return e}
function nn(n){return n<10?'00'+n:n<100?'0'+n:n}
function mm(p){return(parseInt((p-1)/10)%10)+(((p-1)%10)*3)}"#;

static SCRIPT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"<script language="javascript">([\s\S]*?)</script>"#).ok());
static URL_LOGIC_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"s="'\s*\+\s*(.*?)\s*\+\s*'"\s*draggable"#).ok());

pub struct Comicabc {
    info: SourceInfo,
    net: Net,
}

impl Comicabc {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "無限動漫".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("無限動漫 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    fn parse_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let card_selector = parse_selector("div.cu-grid .cu-card")?;
        let title_selector = parse_selector(".cu-title")?;
        let link_selector = parse_selector("a.cu-title, a.cu-cover")?;
        let image_selector = parse_selector("img")?;
        let mut mangas = Vec::new();
        for card in doc.select(&card_selector) {
            let Some(title) = card.select(&title_selector).next().map(jsoup_text) else {
                return Err(SourceError::Other("missing .cu-title".to_owned()));
            };
            let href = match card.select(&link_selector).next() {
                Some(link) => abs_url(base, link, "href"),
                None => abs_url(base, card, "href"),
            };
            let thumbnail_url = card.select(&image_selector).next().map(|image| {
                let src = abs_url(base, image, "data-cc-src");
                if src.is_empty() {
                    abs_url(base, image, "src")
                } else {
                    src
                }
            });
            mangas.push(SManga {
                url: strip_domain(&href),
                title: Some(title),
                thumbnail_url,
                artist: None,
                author: None,
                description: None,
                genre: None,
                status: UNKNOWN_STATUS,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            });
        }
        let next_selector = parse_selector("div.pager a span.mdi-skip-next")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_selector).next().is_some(),
        })
    }
}

fn substring_after(text: &str, delimiter: &str) -> String {
    match text.split_once(delimiter) {
        Some((_, rest)) => rest.to_owned(),
        None => text.to_owned(),
    }
}

fn substring_before(text: &str, delimiter: &str) -> String {
    match text.split_once(delimiter) {
        Some((head, _)) => head.to_owned(),
        None => text.to_owned(),
    }
}

fn details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    let title_selector = parse_selector(".item_content_box .h2")?;
    let Some(title) = doc.select(&title_selector).next().map(jsoup_text) else {
        return Err(SourceError::Other(
            "missing .item_content_box .h2".to_owned(),
        ));
    };
    let cover_selector = parse_selector(".item-cover img")?;
    let author_selector = parse_selector(".item_content_box .item-info-author")?;
    let desc_selector = parse_selector(".item_content_box .item_info_detail")?;
    let status_selector = parse_selector(".item_content_box .item-info-status")?;
    let author = doc
        .select(&author_selector)
        .next()
        .map(jsoup_text)
        .map(|text| substring_after(&text, "作者: "));
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        thumbnail_url: doc
            .select(&cover_selector)
            .next()
            .map(|image| abs_url(base, image, "src")),
        artist: author.clone(),
        author,
        description: doc.select(&desc_selector).next().map(jsoup_text),
        genre: None,
        status: match doc
            .select(&status_selector)
            .next()
            .map(jsoup_text)
            .as_deref()
        {
            Some("連載中") => ONGOING_STATUS,
            Some("已完結") => COMPLETED_STATUS,
            _ => UNKNOWN_STATUS,
        },
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn chapter_url(element: &scraper::ElementRef<'_>, base: &Url) -> String {
    let onclick = element.attr("onclick").unwrap_or_default();
    if onclick.contains("cview") {
        let params = substring_before(&substring_after(onclick, "cview('"), "'");
        let comic_id = substring_before(&params, "-");
        let chapter_id = substring_before(&substring_after(&params, "-"), ".html");
        return format!("{CHAPTERS_BASE_URL}/online/new-{comic_id}.html?ch={chapter_id}");
    }
    let href = element.attr("href").unwrap_or_default();
    if href.starts_with("/online/") {
        format!("{CHAPTERS_BASE_URL}{href}")
    } else if href.starts_with("http") {
        href.to_owned()
    } else {
        abs_url(base, *element, "href")
    }
}

fn chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let selector = parse_selector("#chapters a, .comic_chapters a")?;
    let mut chapters: Vec<SChapter> = doc
        .select(&selector)
        .map(|element| SChapter {
            url: chapter_url(&element, base),
            name: jsoup_text(element),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        })
        .collect();
    chapters.reverse();
    Ok(chapters)
}

fn pages_from_scripts(html: &str, page_url: &str) -> Result<Vec<String>, SourceError> {
    let marker = r##"$("#comics-pics")"##;
    let script = SCRIPT_RE
        .as_ref()
        .into_iter()
        .flat_map(|regex| regex.captures_iter(html))
        .filter_map(|captures| captures.get(1))
        .map(|found| found.as_str())
        .find(|content| content.contains(&format!("{marker}.html(xx)")))
        .ok_or_else(|| SourceError::Other(MISSING_SCRIPT_ERROR.to_owned()))?;
    let replaced = script.replace("document.location", &format!("'{page_url}'"));
    let content = replaced
        .split_once(marker)
        .map_or(&*replaced, |(head, _)| head);
    let logic = URL_LOGIC_RE
        .as_ref()
        .and_then(|regex| regex.captures(content))
        .and_then(|captures| captures.get(1))
        .map(|found| found.as_str().to_owned())
        .ok_or_else(|| SourceError::Other(MISSING_LOGIC_ERROR.to_owned()))?;
    let script = format!(
        "{J_JS_FUNCTIONS}\n{content}\n\nvar urls = [];\nfor (var j = 1; j <= ps; j++) {{\n    var s = 'https:' + unescape({logic});\n    urls.push(s);\n}}\nurls;"
    );
    let runtime = rquickjs::Runtime::new()
        .map_err(|error| SourceError::Other(format!("quickjs: {error}")))?;
    let js_context = rquickjs::Context::full(&runtime)
        .map_err(|error| SourceError::Other(format!("quickjs: {error}")))?;
    js_context
        .with(|ctx| ctx.eval::<Vec<String>, _>(script))
        .map_err(|error| SourceError::Other(format!("quickjs: {error}")))
}

#[async_trait]
impl Source for Comicabc {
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(format!("{BASE_URL}/comic/h-{page}.html"))
            .await?;
        Self::parse_list(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(format!("{BASE_URL}/comic/u-{page}.html"))
            .await?;
        Self::parse_list(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let result = {
            let (doc, base) = self.get_doc(search_url(query, page)?).await?;
            Self::parse_list(&doc, &base)?
        };
        if result.mangas.is_empty() && page == 1 {
            let converted = to_traditional(query);
            if converted != query {
                let (doc, base) = self.get_doc(search_url(&converted, 1)?).await?;
                return Self::parse_list(&doc, &base);
            }
        }
        Ok(result)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        let mut details = details(&doc, &base, &manga)?;
        details.initialized = true;
        let chapters = chapters(&doc, &base)?;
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self.net.send(Request::get(&chapter.url)).await?.success()?;
        let page_url = response.url.clone();
        let urls = pages_from_scripts(&response.text(), &page_url)?;
        Ok(urls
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
            .filter(|url| !url.is_empty())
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
            .send(Request::get(url).header("Referer", format!("{CHAPTERS_BASE_URL}/")))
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

fn search_url(query: &str, page: i32) -> Result<String, SourceError> {
    let mut url = Url::parse(&format!("{BASE_URL}/member/search.aspx"))
        .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
    url.query_pairs_mut()
        .append_pair("key", query)
        .append_pair("page", &page.to_string());
    Ok(url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_fields_after_the_author_label() {
        assert_eq!(substring_after("作者: Someone", "作者: "), "Someone");
        assert_eq!(substring_after("Someone", "作者: "), "Someone");
    }

    #[test]
    fn builds_the_chapter_url_from_the_onclick_params() {
        let fragment = Html::parse_fragment(
            "<a href='#' onclick=\"cview('17224-380.html',24,1);return false;\">第380話</a>",
        );
        let base = Url::parse(BASE_URL).unwrap();
        let anchor = fragment
            .select(&parse_selector("a").unwrap_or_else(|_| parse_selector("a").unwrap()))
            .next()
            .expect("anchor");
        assert_eq!(
            chapter_url(&anchor, &base),
            "https://articles.onemoreplace.tw/online/new-17224.html?ch=380"
        );
    }

    #[test]
    fn builds_the_search_url() {
        assert_eq!(
            search_url("love", 2).as_deref(),
            Ok("https://www.8comic.com/member/search.aspx?key=love&page=2")
        );
    }
}
