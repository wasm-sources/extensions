#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;
mod unpacker;

use std::fmt::Write;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::unpacker::unpack;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.manben.com";
const SOURCE_ID: i64 = 892_336_160_513_258_160;
const PAGE_SIZE: usize = 10;
const FILTER_HINT: &str = "搜索关键词时筛选无效";

const SORT_OPTIONS: &[(&str, &str)] = &[("热门人气", "4"), ("更新时间", "2")];
const STATUS_OPTIONS: &[(&str, &str)] = &[("全部", "0"), ("连载", "1"), ("完结", "2")];
const GENRE_OPTIONS: &[(&str, &str)] = &[
    ("全部", "0"),
    ("搞笑", "37"),
    ("奇幻", "14"),
    ("热血", "31"),
    ("悬疑", "17"),
    ("格斗", "28"),
    ("科幻", "25"),
    ("励志", "10"),
    ("校园", "1"),
    ("爱情", "26"),
    ("日常", "7"),
    ("战争", "12"),
    ("其他", "3"),
];
const READER_OPTIONS: &[(&str, &str)] = &[
    ("全部", "0"),
    ("少年向", "1"),
    ("少女向", "2"),
    ("青年向", "3"),
];
const AREA_OPTIONS: &[(&str, &str)] = &[
    ("全部", "0"),
    ("港台", "35"),
    ("日韩", "36"),
    ("大陆", "37"),
    ("欧美", "52"),
];

static AUTHOR_SEPARATOR: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s{2,}").ok());

#[derive(Deserialize)]
struct Manga {
    #[serde(rename = "Url")]
    url: String,
    #[serde(rename = "Title")]
    title: String,
    #[serde(rename = "BigPic")]
    cover: Option<String>,
    #[serde(rename = "Author")]
    authors: Option<Vec<String>>,
    #[serde(rename = "TagList")]
    tags: Option<Vec<String>>,
    #[serde(rename = "Status")]
    status: Option<String>,
}

impl Manga {
    fn to_manga(&self) -> SManga {
        let authors = self.authors.as_ref().map(|authors| authors.join(", "));
        let tags = self.tags.as_ref().map(|tags| tags.join(", "));
        SManga {
            url: self.url.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover.clone(),
            author: authors.filter(|authors| !authors.is_empty()),
            genre: tags.filter(|tags| !tags.is_empty()),
            status: match self.status.as_deref() {
                Some("连载中") => 1,
                Some("已完结") => 2,
                _ => 0,
            },
            ..SManga::default()
        }
    }
}

pub struct Manben {
    info: SourceInfo,
    net: Net,
}

impl Manben {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "漫本".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("漫本 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn select_value(
        options: &[(&'static str, &'static str)],
        change: Option<&FilterChange>,
    ) -> &'static str {
        change
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|state| options.get(state))
            .or_else(|| options.first())
            .map_or("", |(_, value)| *value)
    }

    async fn manga_list_url(
        &self,
        url: &str,
        page: &str,
        body: String,
    ) -> Result<MangasPage, SourceError> {
        let request = Request::post(url, body.into_bytes())
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Referer", format!("{BASE_URL}{page}"));
        let response = self.net.send(request).await?.success()?;
        let mangas: Vec<Manga> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(MangasPage {
            has_next_page: mangas.len() >= PAGE_SIZE,
            mangas: mangas.iter().map(Manga::to_manga).collect(),
        })
    }

    async fn manga_list(
        &self,
        page: i32,
        sort: &str,
        status: &str,
        genre: &str,
        reader: &str,
        area: &str,
    ) -> Result<MangasPage, SourceError> {
        let body = form_body(&[
            ("t", "2"),
            ("pageindex", &page.to_string()),
            ("sc", "1"),
            ("tsort", sort),
            ("tagid", genre),
            ("tst", status),
            ("tarea", area),
            ("tgroup", reader),
            ("tnm", ""),
        ]);
        self.manga_list_url(
            &format!("{BASE_URL}/mh-list/pagerdata.ashx"),
            "/mh-list/",
            body,
        )
        .await
    }
}

fn form_body(fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .map(|(name, value)| format!("{}={}", form_encode(name), form_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn form_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        match byte {
            b' ' => out.push('+'),
            b'*' | b'-' | b'.' | b'_' => out.push(char::from(byte)),
            _ if byte.is_ascii_alphanumeric() => out.push(char::from(byte)),
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[async_trait]
impl Source for Manben {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let select = |name: &str, options: &[(&str, &str)]| Filter::Select {
            name: name.to_owned(),
            values: options
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        };
        Ok(vec![
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
            select("排序", SORT_OPTIONS),
            select("状态", STATUS_OPTIONS),
            select("题材", GENRE_OPTIONS),
            select("读者", READER_OPTIONS),
            select("地区", AREA_OPTIONS),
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
        self.manga_list(page, "4", "0", "0", "0", "0").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(page, "2", "0", "0", "0", "0").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let change = |position: i32| filters.iter().find(|change| change.position == position);
        if query.trim().is_empty() {
            return self
                .manga_list(
                    page,
                    Self::select_value(SORT_OPTIONS, change(1)),
                    Self::select_value(STATUS_OPTIONS, change(2)),
                    Self::select_value(GENRE_OPTIONS, change(3)),
                    Self::select_value(READER_OPTIONS, change(4)),
                    Self::select_value(AREA_OPTIONS, change(5)),
                )
                .await;
        }
        let body = form_body(&[
            ("t", "7"),
            ("pageindex", &page.to_string()),
            ("title", query.trim()),
            ("f", "0"),
        ]);
        self.manga_list_url(&format!("{BASE_URL}/pagerdata.ashx"), "/search", body)
            .await
    }

    async fn manga_update(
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
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid response url: {error}")))?;
        let doc = Html::parse_document(&response.text());
        parse_details(&doc, &base, &mut manga)?;
        manga.initialized = true;
        let chapters = parse_chapters(&doc, &base)?;
        Ok(MangaUpdate {
            manga,
            chapters,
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
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let script = doc
            .select(&selector("script")?)
            .map(|script| script.text().collect::<String>())
            .find(|text| text.contains("newImgs"))
            .ok_or_else(|| SourceError::Other("missing page script".to_owned()))?;
        let unpacked = unpack(&script);
        let payload = unpacked
            .split_once("newImgs=")
            .map_or(unpacked.as_str(), |(_, after)| after);
        let payload = payload
            .split_once(';')
            .map_or(payload, |(before, _)| before);
        let images: Vec<String> = serde_json::from_str(payload)
            .map_err(|error| SourceError::Other(format!("image json: {error}")))?;
        Ok(images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: response.url.clone(),
                image_url: Some(image.clone()),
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
            .send(Request::get(url).header("Referer", page.url.clone()))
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

fn parse_details(doc: &Html, base: &Url, manga: &mut SManga) -> Result<(), SourceError> {
    let details = doc
        .select(&selector("div.detailTop")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing details".to_owned()))?;
    let fields = details.select(&selector("p.subtitle")?).collect::<Vec<_>>();
    manga.title = Some(jsoup_text(
        details
            .select(&selector("p.title")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing title".to_owned()))?,
    ));
    manga.thumbnail_url = details
        .select(&selector("img.cover")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    manga.author = fields
        .iter()
        .find(|field| jsoup_text(**field).starts_with("作者"))
        .map(|field| after_colon(&raw_text(*field)))
        .and_then(|authors| {
            let separator = AUTHOR_SEPARATOR.as_ref()?;
            let author = separator
                .split(&authors)
                .map(str::trim)
                .filter(|author| !author.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            (!author.is_empty()).then_some(author)
        });
    manga.genre = fields
        .iter()
        .find(|field| jsoup_text(**field).starts_with("类型"))
        .map(|field| jsoup_text(*field))
        .map(|genres| after_colon(&genres))
        .and_then(|genres| {
            let genres = genres
                .split('/')
                .map(str::trim)
                .filter(|genre| !genre.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            (!genres.is_empty()).then_some(genres)
        });
    manga.description = markdown::description(
        doc.select(&selector("div.detailContent > p")?)
            .next()
            .map(jsoup_text)
            .as_deref(),
    );
    Ok(())
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let groups: Vec<String> = doc
        .select(&selector("ul.detailSelectBar > li")?)
        .map(own_text)
        .collect();
    let mut chapters = Vec::new();
    for (index, group) in doc
        .select(&selector("div.chapter.swiper-slide")?)
        .enumerate()
    {
        let mut group_chapters: Vec<SChapter> = group
            .select(&selector("ul.chapterList > li > a")?)
            .map(|link| SChapter {
                url: encoded_path(&abs_url(base, link, "href")),
                name: jsoup_text(link),
                scanlator: groups.get(index).cloned(),
                ..SChapter::default()
            })
            .collect();
        group_chapters.reverse();
        chapters.extend(group_chapters);
    }
    Ok(chapters)
}

fn after_colon(text: &str) -> String {
    text.split_once('：')
        .map_or_else(|| text.to_owned(), |(_, after)| after.to_owned())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn raw_text(element: ElementRef<'_>) -> String {
    element.text().collect::<String>()
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(inner) if inner.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn encoded_path(url: &str) -> String {
    Url::parse(url).map_or_else(|_| url.to_owned(), |url| url.path().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_form_bodies_like_okhttp() {
        assert_eq!(form_encode("a b"), "a+b");
        assert_eq!(form_encode("第20回"), "%E7%AC%AC20%E5%9B%9E");
        assert_eq!(form_encode("a&b=c"), "a%26b%3Dc");
        assert_eq!(
            form_body(&[("t", "7"), ("title", "love"), ("f", "0")]),
            "t=7&title=love&f=0"
        );
    }

    #[test]
    fn reads_filter_values_by_position() {
        let filters = [FilterChange {
            position: 2,
            select_state: Some(2),
            ..FilterChange::default()
        }];
        let change = filters.iter().find(|change| change.position == 2);
        assert_eq!(Manben::select_value(STATUS_OPTIONS, change), "2");
        assert_eq!(Manben::select_value(STATUS_OPTIONS, None), "0");
    }

    #[test]
    fn maps_listed_statuses() {
        let manga: Manga = serde_json::from_str(
            r#"{"Url":"/m1/","Title":"T","BigPic":null,"Author":["a","b"],"TagList":[],"Status":"已完结"}"#,
        )
        .unwrap();
        let manga = manga.to_manga();
        assert_eq!(manga.status, 2);
        assert_eq!(manga.author.as_deref(), Some("a, b"));
        assert_eq!(manga.genre, None);
    }

    #[test]
    fn splits_authors_on_long_spaces() {
        let separator = AUTHOR_SEPARATOR.as_ref().unwrap();
        let authors = separator
            .split(&after_colon(
                "作者：                       牛佬                ",
            ))
            .map(str::trim)
            .filter(|author| !author.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        assert_eq!(authors, "牛佬");
        assert_eq!(after_colon("类型：格斗/热血"), "格斗/热血");
    }
}
