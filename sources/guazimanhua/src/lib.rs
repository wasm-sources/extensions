#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.guazimanhua.com";
const SOURCE_ID: i64 = 9_103_931_521_355_991_619;
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";

const GENRE_LABELS: [&str; 24] = [
    "全部", "耽美", "恋爱", "校园", "霸总", "都市", "穿越", "古风", "玄幻", "奇幻", "科幻", "灵异",
    "动作", "悬疑", "冒险", "搞笑", "热血", "恐怖", "系统", "逆袭", "脑洞", "复仇", "真人", "其它",
];
const GENRE_IDS: [&str; 24] = [
    "0", "41", "9", "29", "5", "42", "8", "23", "25", "31", "22", "21", "54", "11", "30", "15",
    "13", "14", "148", "97", "55", "61", "17", "27",
];
const REGION_LABELS: [&str; 6] = ["全部", "大陆", "欧美", "港台", "日韩", "国漫"];
const REGION_IDS: [&str; 6] = ["0", "42", "43", "77", "78", "338"];
const AUDIENCE_LABELS: [&str; 3] = ["全部", "男频", "女频"];
const AUDIENCE_IDS: [&str; 3] = ["0", "1", "2"];
const STATUS_LABELS: [&str; 3] = ["全部", "连载中", "已完结"];
const STATUS_IDS: [&str; 3] = ["0", "2", "1"];
const SORT_LABELS: [&str; 4] = ["今日热门", "人气", "更新", "评分"];
const SORT_IDS: [&str; 4] = ["daily", "hits", "update", "score"];

pub struct Guazimanhua {
    info: SourceInfo,
    net: Net,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for character in raw.chars() {
        if matches!(character, ' ' | '\t' | '\n' | '\r' | '\x0C' | '\u{00A0}') {
            pending_space = true;
        } else if !matches!(character, '\u{200B}' | '\u{2060}' | '\u{FEFF}') {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(character);
        }
    }
    out
}

fn own_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for child in element.children() {
        match child.value() {
            Node::Text(node) => raw.push_str(&node.text),
            Node::Element(node) if node.name() == "br" => raw.push(' '),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for character in raw.chars() {
        if matches!(character, ' ' | '\t' | '\n' | '\r' | '\x0C' | '\u{00A0}') {
            pending_space = true;
        } else if !matches!(character, '\u{200B}' | '\u{2060}' | '\u{FEFF}') {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(character);
        }
    }
    out
}

fn split_origin(url: &str) -> (&str, &str) {
    url.find("://").map_or(("", url), |scheme| {
        let host_start = scheme + 3;
        let end = url[host_start..]
            .find('/')
            .map_or(url.len(), |slash| host_start + slash);
        (&url[..end], &url[end..])
    })
}

fn normalise_path(path: &str) -> String {
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    let mut out = format!("/{}", segments.join("/"));
    if path.ends_with('/') && !out.ends_with('/') {
        out.push('/');
    }
    out
}

fn resolve_url(base: &str, relative: &str) -> String {
    if relative.contains("://") {
        return relative.to_owned();
    }
    let (origin, base_path) = split_origin(base);
    let base_path = base_path.split('?').next().unwrap_or_default();
    if relative.starts_with('/') {
        return format!("{origin}{}", normalise_path(relative));
    }
    let directory = base_path
        .rfind('/')
        .map_or("/", |slash| &base_path[..=slash]);
    format!(
        "{origin}{}",
        normalise_path(&format!("{directory}{relative}"))
    )
}

fn without_domain(base: &str, element: ElementRef<'_>) -> String {
    element
        .attr("href")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map_or_else(String::new, |value| {
            let resolved = resolve_url(base, value);
            let (origin, path) = split_origin(&resolved);
            if origin.is_empty() {
                resolved
            } else {
                path.to_owned()
            }
        })
}

fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "筛选条件（应用后需重新搜索）".to_owned(),
        },
        Filter::Select {
            name: "分类".to_owned(),
            values: GENRE_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "地区".to_owned(),
            values: REGION_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "受众".to_owned(),
            values: AUDIENCE_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "进度".to_owned(),
            values: STATUS_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "排序".to_owned(),
            values: SORT_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            default: 1,
        },
    ]
}

fn selected_state(filters: &[FilterChange], position: i32, default: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or_else(|| usize::try_from(default).unwrap_or(0))
}

fn id_at<'a>(ids: &'a [&'a str], state: usize) -> &'a str {
    ids.get(state).copied().unwrap_or_default()
}

fn parse_manga_list(document: &Html) -> Result<MangasPage, SourceError> {
    let card_sel = selector("article.card")?;
    let title_sel = selector("h3 a")?;
    let cover_sel = selector("a.cover-wrap")?;
    let image_sel = selector("img.cover")?;
    let meta_sel = selector("div.meta")?;
    let mut mangas = Vec::new();
    for card in document.select(&card_sel) {
        let Some(title) = card.select(&title_sel).next() else {
            return Err(SourceError::Other("missing card title".to_owned()));
        };
        let Some(cover) = card.select(&cover_sel).next() else {
            return Err(SourceError::Other("missing cover link".to_owned()));
        };
        mangas.push(SManga {
            title: Some(text(title)),
            url: cover.attr("href").unwrap_or_default().to_owned(),
            thumbnail_url: card
                .select(&image_sel)
                .next()
                .and_then(|img| img.attr("src"))
                .filter(|src| !src.is_empty())
                .map(str::to_owned),
            author: card
                .select(&meta_sel)
                .next()
                .map(own_text)
                .map(|meta| {
                    meta.split_once(" · ")
                        .map_or(meta.as_str(), |(author, _)| author)
                        .to_owned()
                })
                .filter(|author| !author.is_empty()),
            ..SManga::default()
        });
    }
    let pager_sel = selector("nav.pager a")?;
    let has_next_page = document
        .select(&pager_sel)
        .any(|anchor| text(anchor) == ">");
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

impl Guazimanhua {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "瓜子漫画".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("瓜子漫画 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    fn get_request(url: String) -> Request {
        Request::get(url).header("User-Agent", USER_AGENT)
    }

    async fn get_doc(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Self::get_request(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn listing(&self, url: Url) -> Result<MangasPage, SourceError> {
        let doc = self.get_doc(url.into()).await?;
        parse_manga_list(&doc)
    }

    fn chapters(doc: &Html, base: &str) -> Result<Vec<SChapter>, SourceError> {
        let sel = selector("section.mobile-comic-all-chapters div.mobile-chapter-grid a")?;
        Ok(doc
            .select(&sel)
            .map(|anchor| SChapter {
                url: without_domain(base, anchor),
                name: text(anchor),
                chapter_number: -1.0,
                scanlator: None,
                date_upload: 0,
                memo: Map::new(),
                ..Default::default()
            })
            .collect())
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Self::get_request(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

fn category_url() -> Result<Url, SourceError> {
    Url::parse(&format!("{BASE_URL}/category.php"))
        .map_err(|error| SourceError::Other(format!("invalid category url: {error}")))
}

#[async_trait]
impl Source for Guazimanhua {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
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
        let url = Url::parse(&format!("{BASE_URL}/category.php?sort=hits&page={page}"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        self.listing(url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Url::parse(&format!("{BASE_URL}/category.php?sort=update&page={page}"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        self.listing(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = category_url()?;
        let page = page.to_string();
        {
            let mut pairs = url.query_pairs_mut();
            if !query.is_empty() {
                pairs.append_pair("keyword", query);
            }
            let genre = selected_state(filters, 1, 0);
            if genre != 0 {
                pairs.append_pair("cid", id_at(&GENRE_IDS, genre));
            }
            let region = selected_state(filters, 2, 0);
            if region != 0 {
                pairs.append_pair("city", id_at(&REGION_IDS, region));
            }
            let audience = selected_state(filters, 3, 0);
            if audience != 0 {
                pairs.append_pair("audience", id_at(&AUDIENCE_IDS, audience));
            }
            let status = selected_state(filters, 4, 0);
            if status != 0 {
                pairs.append_pair("is_end", id_at(&STATUS_IDS, status));
            }
            let sort = id_at(&SORT_IDS, selected_state(filters, 5, 1));
            pairs.append_pair("sort", sort);
            pairs.append_pair("page", &page);
        }
        self.listing(url).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let page_url = Self::manga_url(&manga);
        let doc = self.get_doc(page_url.clone()).await?;
        if let Some(title) = doc.select(&selector("div.mobile-comic-title")?).next() {
            manga.title = Some(text(title));
        }
        if let Some(img) = doc.select(&selector("img.mobile-comic-cover")?).next() {
            manga.thumbnail_url = Some(
                img.attr("src")
                    .map_or_else(String::new, |src| resolve_url(&page_url, src)),
            );
        }
        if let Some(description) = doc.select(&selector("p.mobile-comic-desc")?).next() {
            manga.description = Some(text(description));
        }
        if let Some(genre) = doc.select(&selector("p.mobile-comic-tags")?).next() {
            manga.genre = Some(text(genre));
        }
        let span_sel = selector("span")?;
        let author_sel = selector("b")?;
        let author = doc
            .select(&selector("div.cinema-strip > div")?)
            .find(|row| {
                row.select(&span_sel)
                    .next()
                    .is_some_and(|span| text(span) == "作者")
            })
            .and_then(|row| row.select(&author_sel).next())
            .map(text)
            .filter(|author| !author.is_empty());
        if let Some(author) = author {
            manga.author = Some(author);
        }
        let meta = doc
            .select(&selector("p.mobile-comic-meta")?)
            .next()
            .map_or_default(text);
        manga.status = if meta.contains("完结") {
            2
        } else {
            i32::from(meta.contains("连载"))
        };
        manga.initialized = true;
        let chapters = Self::chapters(&doc, &page_url)?;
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let doc = self.get_doc(Self::chapter_url(chapter)).await?;
        Ok(doc
            .select(&selector(
                "section.reader-images img, section[data-reader-images] img",
            )?)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(
                    img.attr("src")
                        .map_or_else(String::new, |src| resolve_url(BASE_URL, src)),
                ),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_urls_carry_the_selected_filters() {
        let mut url = category_url().unwrap();
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("keyword", "love");
            pairs.append_pair("sort", id_at(&SORT_IDS, selected_state(&[], 5, 1)));
            pairs.append_pair("page", "1");
        }
        assert_eq!(
            url.as_str(),
            "https://www.guazimanhua.com/category.php?keyword=love&sort=hits&page=1"
        );
        let filters = [FilterChange {
            position: 1,
            select_state: Some(3),
            ..FilterChange::default()
        }];
        assert_eq!(id_at(&GENRE_IDS, selected_state(&filters, 1, 0)), "29");
    }

    #[test]
    fn own_text_reads_only_direct_text() {
        let doc = Html::parse_document(
            "<div class='meta'>Decrecy Kim\u{00A0}Minseok · 穿越<span>1</span></div>",
        );
        let meta = doc.select(&selector("div.meta").unwrap()).next().unwrap();
        assert_eq!(own_text(meta), "Decrecy Kim Minseok · 穿越");
    }

    #[test]
    fn meta_author_is_the_part_before_the_first_separator() {
        let split = |meta: &str| {
            meta.split_once(" · ")
                .map_or(meta, |(author, _)| author)
                .to_owned()
        };
        assert_eq!(split("之画文化 · 穿越 · 冒险"), "之画文化");
        assert_eq!(split("· 校园 · 完结"), "· 校园");
        assert_eq!(split("Solo"), "Solo");
    }
}
