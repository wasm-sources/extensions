#[cfg(target_arch = "wasm32")]
mod wasm;

mod publus;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;
use url::form_urlencoded;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://dbook.docomo.ne.jp";
const API_URL: &str = "https://dxp-system.docomo.ne.jp";
const SESSION_URL: &str = "https://rs4x.mw-pf.jp";
const SOURCE_ID: i64 = 2_833_994_049_092_509_182;
const CONFIG_PACK: &str = "configuration_pack.json";

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "center",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dd",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "legend",
    "li",
    "main",
    "menu",
    "menuitem",
    "nav",
    "ol",
    "optgroup",
    "option",
    "p",
    "param",
    "pre",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "ul",
];

pub struct Docomo {
    info: SourceInfo,
    net: Net,
}

impl Docomo {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Docomo".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Docomo ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&url).await?;
        parse_list(&doc, &base)
    }

    async fn fetch_chapters(&self, series_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let item_sel = selector(".o-series-list__card-item")?;
        let card_sel = selector(".o-series-list__card")?;
        let title_sel = selector(".o-series-list__card-title")?;
        let mut chapters = Vec::new();
        let mut page = 1;
        loop {
            let url = format!(
                "{API_URL}/element/seriesshelf/get_contents?seriesId={}&order=a&page={page}",
                query_encode(series_id)
            );
            let response = self.net.send(Request::get(&url)).await?.success()?;
            let result: ChaptersResponse = serde_json::from_str(&response.text())
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let fragment = Html::parse_fragment(&result.html);
            for item in fragment.select(&item_sel) {
                let card = item
                    .select(&card_sel)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing chapter card".to_owned()))?;
                let name = item
                    .select(&title_sel)
                    .next()
                    .map(jsoup_text)
                    .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
                chapters.push(SChapter {
                    url: card.attr("data-product_id").unwrap_or("").to_owned(),
                    name,
                    ..SChapter::default()
                });
            }
            if !result.has_next {
                break;
            }
            page += 1;
        }
        chapters.reverse();
        Ok(chapters)
    }

    async fn fetch_pages(&self, content_url: &str) -> Result<Vec<Page>, SourceError> {
        let base = Url::parse(content_url)
            .map_err(|error| SourceError::Other(format!("invalid url {content_url}: {error}")))?;
        let config_url = base
            .join(CONFIG_PACK)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let response = self.net.send(Request::get(config_url.as_str())).await?;
        if response.code == 403 {
            return Err(SourceError::Other(
                "Log in via WebView and purchase this product to read.".to_owned(),
            ));
        }
        let text = response.success()?.text();
        let root: serde_json::Value =
            serde_json::from_str(&text).map_err(|error| SourceError::Other(error.to_string()))?;

        let (config, keys) = match root.get("data").and_then(serde_json::Value::as_str) {
            Some(data) => {
                let decoded = publus::decode(data, CONFIG_PACK)?;
                let config: serde_json::Value = serde_json::from_str(&decoded.json)
                    .map_err(|error| SourceError::Other(error.to_string()))?;
                (config, decoded.keys)
            }
            None => (root, Vec::new()),
        };

        let contents = config
            .get("configuration")
            .and_then(|value| value.get("contents"))
            .ok_or_else(|| {
                SourceError::Other("Configuration not found in decrypted JSON".to_owned())
            })?;
        let entries: Vec<ContentEntry> = serde_json::from_value(contents.clone())
            .map_err(|error| SourceError::Other(error.to_string()))?;

        let mut pages = Vec::with_capacity(entries.len());
        for entry in entries {
            let page = config
                .get(&entry.file)
                .ok_or_else(|| {
                    SourceError::Other(format!("Page config not found for {}", entry.file))
                })
                .and_then(|value| {
                    serde_json::from_value::<PageConfig>(value.clone())
                        .map_err(|error| SourceError::Other(error.to_string()))
                })?
                .file_link_info
                .page_link_info_list
                .into_iter()
                .next()
                .ok_or_else(|| SourceError::Other("Page config not found".to_owned()))?
                .page;

            let filename = publus::generate_filename(&entry.file, &keys, page.no);
            let image_url = base
                .join(&filename)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let fragment = fragment_json(&entry.file, &page, &keys);
            pages.push(Page {
                index: entry.index,
                url: String::new(),
                image_url: Some(format!("{image_url}#{fragment}")),
                music_key: None,
            });
        }
        Ok(pages)
    }
}

fn fragment_json(file: &str, page: &PageDetails, keys: &[Vec<i32>]) -> String {
    let empty = Vec::new();
    let key_one = keys.first().unwrap_or(&empty);
    let key_two = keys.get(1).unwrap_or(&empty);
    let key_three = keys.get(2).unwrap_or(&empty);
    let text = serde_json::to_string(file).unwrap_or_default();
    let first_key = serde_json::to_string(key_one).unwrap_or_default();
    let second_key = serde_json::to_string(key_two).unwrap_or_default();
    let third_key = serde_json::to_string(key_three).unwrap_or_default();
    let mut fragment = format!(
        "{{\"file\":{text},\"no\":{},\"ns\":{},\"ps\":{},\"rs\":{},\"bw\":{},\"bh\":{},\"cw\":{},\"ch\":{},\"k1\":{first_key},\"k2\":{second_key},\"k3\":{third_key}",
        page.no,
        page.ns,
        page.ps,
        page.rs,
        page.block_width,
        page.block_height,
        page.size.width,
        page.size.height
    );
    if page.dummy_width.is_none() {
        fragment.push_str(",\"s\":false");
    }
    fragment.push('}');
    fragment
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    for node in element.descendants() {
        match node.value() {
            Node::Text(text) => append_normalised(&mut out, &text.text),
            Node::Element(inner) => {
                let name = inner.name();
                if !out.is_empty()
                    && !out.ends_with(' ')
                    && (name == "br" || BLOCK_TAGS.contains(&name))
                {
                    out.push(' ');
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    out.trim_end_matches(' ').to_owned()
}

fn append_normalised(out: &mut String, text: &str) {
    for character in text.chars() {
        if matches!(character, ' ' | '\t' | '\n' | '\r' | '\u{c}') {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push(character);
        }
    }
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw: &str) -> String {
    Url::parse(raw).map_or_else(
        |_| raw.to_owned(),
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

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'*' | b'%') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn parse_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = selector(".o-ranking-list__item, .o-card-list-light__item")?;
    let link_sel = selector("a[href*=\"/item/\"]")?;
    let title_sel = selector(".m-basic-card__title, .m-card-light__title")?;
    let img_sel = selector("img.cd-cover")?;
    let next_sel = selector(".m-pager__next")?;
    let next_link_sel = selector("a")?;
    let current_sel = selector(".m-pager__list li.-current")?;

    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let link = item
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing item link".to_owned()))?;
        let title = item
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing item title".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(title),
            thumbnail_url: item
                .select(&img_sel)
                .next()
                .map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        });
    }

    let has_next_page = match doc.select(&next_sel).next() {
        Some(pager) if !hidden(pager) => pager.select(&next_link_sel).next().is_some(),
        _ => doc.select(&current_sel).next().is_some_and(|current| {
            next_element(current)
                .is_some_and(|next| next.select(&next_link_sel).next().is_some() && !hidden(next))
        }),
    };

    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn next_element(element: ElementRef<'_>) -> Option<ElementRef<'_>> {
    element.next_siblings().find_map(ElementRef::wrap)
}

fn hidden(element: ElementRef<'_>) -> bool {
    element
        .attr("style")
        .is_some_and(|style| style.contains("display"))
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_sel = selector("h1.p-header__title")?;
    let author_sel = selector(".p-information__author-list li a")?;
    let description_sel = selector(".o-product-information__summary-text")?;
    let cover_sel = selector(".p-cover__image img")?;

    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing product title".to_owned()))?;
    let author = doc
        .select(&author_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let description = doc
        .select(&description_sel)
        .next()
        .map(jsoup_text)
        .filter(|text| !text.is_empty());
    let genre = genre_values(doc).join(", ");

    Ok(SManga {
        title: Some(title),
        author: Some(author),
        description,
        thumbnail_url: doc
            .select(&cover_sel)
            .next()
            .map(|img| abs_url(base, img, "src")),
        genre: Some(genre),
        initialized: true,
        ..SManga::default()
    })
}

fn genre_values(doc: &Html) -> Vec<String> {
    let Ok(name_sel) = Selector::parse(".m-data-list__name") else {
        return Vec::new();
    };
    let Ok(link_sel) = Selector::parse("a") else {
        return Vec::new();
    };
    let mut values = Vec::new();
    for name in doc.select(&name_sel) {
        if !jsoup_text(name).contains("ジャンル") {
            continue;
        }
        let Some(data) = next_element(name).filter(|next| {
            next.value()
                .attr("class")
                .is_some_and(|class| class.contains("m-data-list__data"))
        }) else {
            continue;
        };
        values.extend(data.select(&link_sel).map(jsoup_text));
    }
    values
}

fn chapter_url(chapter: &SChapter) -> String {
    format!(
        "{BASE_URL}/view/?cid={}&cti={}&cc=0000",
        query_encode(&chapter.url),
        query_encode(&chapter.name)
    )
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}{}", manga.url)
}

#[derive(Deserialize)]
struct ChaptersResponse {
    html: String,
    #[serde(rename = "hasNext")]
    has_next: bool,
}

#[derive(Deserialize)]
struct ContentEntry {
    index: i32,
    file: String,
}

#[derive(Deserialize)]
struct PageConfig {
    #[serde(rename = "FileLinkInfo")]
    file_link_info: FileLinkInfo,
}

#[derive(Deserialize)]
struct FileLinkInfo {
    #[serde(rename = "PageLinkInfoList")]
    page_link_info_list: Vec<PageLinkInfoWrapper>,
}

#[derive(Deserialize)]
struct PageLinkInfoWrapper {
    #[serde(rename = "Page")]
    page: PageDetails,
}

#[derive(Deserialize)]
struct PageDetails {
    #[serde(rename = "No", default)]
    no: i32,
    #[serde(rename = "NS", default)]
    ns: i64,
    #[serde(rename = "PS", default)]
    ps: i64,
    #[serde(rename = "RS", default)]
    rs: i64,
    #[serde(rename = "BlockWidth", default)]
    block_width: i32,
    #[serde(rename = "BlockHeight", default)]
    block_height: i32,
    #[serde(rename = "DummyWidth", default)]
    dummy_width: Option<i64>,
    #[serde(rename = "Size")]
    size: PageSize,
}

#[derive(Deserialize)]
struct PageSize {
    #[serde(rename = "Width")]
    width: i32,
    #[serde(rename = "Height")]
    height: i32,
}

#[derive(Deserialize)]
struct ContentResponse {
    url: Option<String>,
}

#[async_trait]
impl Source for Docomo {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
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
        self.list(format!("{BASE_URL}/ranking/all/?s=daily&page={page}"))
            .await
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
        self.list(format!(
            "{BASE_URL}/search/?p={page}&q={}&s=sort_seriespop&t=2&ss=1",
            query_encode(query)
        ))
        .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (details, series_id) = {
            let (doc, base) = self.get_doc(&manga_url(&manga)).await?;
            let details = parse_details(&doc, &base)?;
            if !fetch_chapters {
                return Ok(MangaUpdate {
                    manga: details,
                    chapters,
                    related: None,
                });
            }
            let series_sel = selector("input#series_id")?;
            let series_id = doc
                .select(&series_sel)
                .next()
                .and_then(|element| element.attr("value"))
                .ok_or_else(|| SourceError::Other("missing series id".to_owned()))?
                .to_owned();
            (details, series_id)
        };
        let list = self.fetch_chapters(&series_id).await?;
        Ok(MangaUpdate {
            manga: details,
            chapters: list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let sesid = {
            let (doc, _) = self.get_doc(&chapter_url(chapter)).await?;
            let params_sel = selector("#mwrs4b-params")?;
            doc.select(&params_sel)
                .next()
                .and_then(|element| element.attr("data-sesid"))
                .ok_or_else(|| SourceError::Other("missing sesid".to_owned()))?
                .to_owned()
        };

        let body: String = form_urlencoded::Serializer::new(String::new())
            .extend_pairs([("cid", chapter.url.as_str()), ("sesid", sesid.as_str())])
            .finish();
        let response = self
            .net
            .send(Request::post(
                format!("{SESSION_URL}/responder/sessionValidate"),
                body.into_bytes(),
            ))
            .await?
            .success()?;
        let content: ContentResponse = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let content_url = content
            .url
            .ok_or_else(|| SourceError::Other("missing content url".to_owned()))?;
        self.fetch_pages(&content_url).await
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let image_url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
        let url = image_url.split('#').next().unwrap_or_default();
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
    fn chapter_urls_encode_the_title() {
        let chapter = SChapter {
            url: "abc".to_owned(),
            name: "死 ８".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            chapter_url(&chapter),
            "https://dbook.docomo.ne.jp/view/?cid=abc&cti=%E6%AD%BB%20%EF%BC%98&cc=0000"
        );
    }

    #[test]
    fn query_values_keep_okhttp_safe_characters() {
        assert_eq!(query_encode("a-b_c.d*e"), "a-b_c.d*e");
        assert_eq!(query_encode("a+b"), "a%2Bb");
    }
}
