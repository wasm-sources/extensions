#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mycomic.com";
const SOURCE_ID: i64 = 9_119_537_447_562_549_661;
const PREF_LANGUAGE: &str = "pref_key_lang";
const RANK_PREFIX: &str = "rank|";

static CHAPTER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"chapters: (\[\{.*?\}\])").ok());

const SORT_ENTRIES: &[(&str, Option<&str>)] = &[
    ("最新上架", None),
    ("最近更新", Some("-update")),
    ("最高人气", Some("-views")),
    ("日排行", Some(RANK_PREFIX)),
    ("週排行", Some("rank|-week")),
    ("月排行", Some("rank|-month")),
    ("歷史排行", Some("rank|-views")),
];

struct SelectFilter {
    key: &'static str,
    name: &'static str,
    entries: &'static [(&'static str, Option<&'static str>)],
}

const URI_FILTERS: &[SelectFilter] = &[
    SelectFilter {
        key: "filter[country]",
        name: "作品地区",
        entries: &[
            ("所有", None),
            ("日本", Some("japan")),
            ("港台", Some("hongkong")),
            ("歐美", Some("europe")),
            ("內地", Some("china")),
            ("韓國", Some("korea")),
            ("其他", Some("other")),
        ],
    },
    SelectFilter {
        key: "filter[tag]",
        name: "作品类型",
        entries: &[
            ("所有", None),
            ("魔幻", Some("mohuan")),
            ("魔法", Some("mofa")),
            ("熱血", Some("rexue")),
            ("冒險", Some("maoxian")),
            ("懸疑", Some("xuanyi")),
            ("偵探", Some("zhentan")),
            ("愛情", Some("aiqing")),
            ("校園", Some("xiaoyuan")),
            ("搞笑", Some("gaoxiao")),
            ("四格", Some("sige")),
            ("科幻", Some("kehuan")),
            ("神鬼", Some("shengui")),
            ("舞蹈", Some("wudao")),
            ("音樂", Some("yinyue")),
            ("百合", Some("baihe")),
            ("後宮", Some("hougong")),
            ("機戰", Some("jizhan")),
            ("格鬥", Some("gedou")),
            ("恐怖", Some("kongbu")),
            ("萌系", Some("mengxi")),
            ("武俠", Some("wuxia")),
            ("社會", Some("shehui")),
            ("歷史", Some("lishi")),
            ("耽美", Some("danmei")),
            ("勵志", Some("lizhi")),
            ("職場", Some("zhichang")),
            ("生活", Some("shenghuo")),
            ("治癒", Some("zhiyu")),
            ("偽娘", Some("weiniang")),
            ("黑道", Some("heidao")),
            ("戰爭", Some("zhanzheng")),
            ("競技", Some("jingji")),
            ("體育", Some("tiyu")),
            ("美食", Some("meishi")),
            ("腐女", Some("funv")),
            ("宅男", Some("zhainan")),
            ("推理", Some("tuili")),
            ("雜誌", Some("zazhi")),
        ],
    },
    SelectFilter {
        key: "filter[audience]",
        name: "适合受众",
        entries: &[
            ("所有", None),
            ("少女", Some("shaonv")),
            ("少年", Some("shaonian")),
            ("青年", Some("qingnian")),
            ("兒童", Some("ertong")),
            ("通用", Some("tongyong")),
        ],
    },
    SelectFilter {
        key: "filter[year]",
        name: "出品年份",
        entries: &[
            ("所有", None),
            ("2026", Some("2026")),
            ("2025", Some("2025")),
            ("2024", Some("2024")),
            ("2023", Some("2023")),
            ("2022", Some("2022")),
            ("2021", Some("2021")),
            ("2020", Some("2020")),
            ("2019", Some("2019")),
            ("2018", Some("2018")),
            ("2017", Some("2017")),
            ("2016", Some("2016")),
            ("2015", Some("2015")),
            ("2014", Some("2014")),
            ("2013", Some("2013")),
            ("2012", Some("2012")),
            ("2011", Some("2011")),
            ("2010", Some("2010")),
            ("00年代", Some("200x")),
            ("90年代", Some("199x")),
            ("80年代", Some("198x")),
            ("70年代或更早", Some("197x")),
        ],
    },
    SelectFilter {
        key: "filter[end]",
        name: "目前进度",
        entries: &[("所有", None), ("連載中", Some("0")), ("已完結", Some("1"))],
    },
];

pub struct Mycomic {
    info: SourceInfo,
    net: Net,
    language: Mutex<String>,
}

impl Mycomic {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MyComic".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("MyComic ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            language: Mutex::new(String::new()),
        }
    }

    fn language(&self) -> String {
        self.language
            .lock()
            .map_or_else(|_| String::new(), |guard| guard.clone())
    }

    fn request_url(&self) -> String {
        let lang = self.language();
        if lang.is_empty() {
            BASE_URL.to_owned()
        } else {
            format!("{BASE_URL}/{lang}")
        }
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::ListPreference {
            key: Some(PREF_LANGUAGE.to_owned()),
            title: Some("設置首選語言".to_owned()),
            summary: Some("當前：%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.language()),
            default: Some(String::new()),
            entries: vec!["繁體中文".to_owned(), "简体中文".to_owned()],
            entry_values: vec![String::new(), "cn".to_owned()],
        }]
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_document(&response.text());
        Ok((doc, base))
    }

    async fn search_page(
        &self,
        page: i32,
        query: &str,
        selections: &[i32; 6],
    ) -> Result<MangasPage, SourceError> {
        let url = build_search_url(&self.request_url(), page, query, selections)?;
        let is_rank = sort_value(selections[0]).is_some_and(|value| value.starts_with(RANK_PREFIX));
        let (doc, base) = self.get_doc(url.to_string()).await?;
        if is_rank {
            parse_rank(&doc, &base)
        } else {
            parse_list(&doc, &base)
        }
    }

    fn manga_url(manga: &SManga) -> String {
        if manga.url.starts_with("http") {
            manga.url.clone()
        } else {
            format!("{BASE_URL}{}", manga.url)
        }
    }

    fn chapter_url(chapter: &SChapter) -> String {
        if chapter.url.starts_with("http") {
            chapter.url.clone()
        } else {
            format!("{BASE_URL}{}", chapter.url)
        }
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

fn sort_value(state: i32) -> Option<&'static str> {
    SORT_ENTRIES
        .get(usize::try_from(state).unwrap_or(usize::MAX))
        .and_then(|(_, value)| *value)
}

fn build_search_url(
    request_url: &str,
    page: i32,
    query: &str,
    selections: &[i32; 6],
) -> Result<Url, SourceError> {
    let sort = sort_value(selections[0]);
    let is_rank = sort.is_some_and(|value| value.starts_with(RANK_PREFIX));
    let path = if is_rank { "/rank" } else { "/comics" };
    let mut url = Url::parse(&format!("{request_url}{path}"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let mut pairs: Vec<(&str, String)> = Vec::new();
    if !is_rank && !query.is_empty() {
        pairs.push(("q", query.to_owned()));
    }
    if let Some(value) = sort.filter(|value| *value != RANK_PREFIX) {
        pairs.push((
            "sort",
            value.strip_prefix(RANK_PREFIX).unwrap_or(value).to_owned(),
        ));
    }
    for (offset, filter) in URI_FILTERS.iter().enumerate() {
        let state = usize::try_from(
            *selections
                .get(offset + 1)
                .ok_or_else(|| SourceError::Other("invalid selections index".to_owned()))?,
        )
        .unwrap_or(usize::MAX);
        if let Some((_, Some(value))) = filter.entries.get(state) {
            pairs.push((filter.key, (*value).to_owned()));
        }
    }
    if !is_rank && page > 1 {
        pairs.push(("page", page.to_string()));
    }
    if !pairs.is_empty() {
        let mut serializer = url.query_pairs_mut();
        for (key, value) in pairs {
            serializer.append_pair(key, &value);
        }
    }
    Ok(url)
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|_error| SourceError::Other(format!("invalid selector {css}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    let raw = element.attr(attr).unwrap_or("").trim();
    if raw.is_empty() {
        return String::new();
    }
    base.join(raw)
        .map_or_else(|_| String::new(), |url| url.to_string())
}

fn image_attr(base: &Url, element: ElementRef<'_>) -> String {
    if element.attr("data-src").is_some() {
        abs_url(base, element, "data-src")
    } else {
        abs_url(base, element, "src")
    }
}

fn without_domain(url: &str) -> String {
    url.strip_prefix(BASE_URL).unwrap_or(url).to_owned()
}

fn parse_list(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let groups = selector("div.grid > div.group")?;
    let anchor = selector("a")?;
    let image = selector("img")?;
    let mut mangas = Vec::new();
    for group in document.select(&groups) {
        let link = group
            .select(&anchor)
            .next()
            .map_or_else(String::new, |element| abs_url(base, element, "href"));
        let mut manga = SManga {
            url: without_domain(&link),
            ..SManga::default()
        };
        if let Some(img) = group.select(&image).next() {
            manga.title = Some(img.attr("alt").unwrap_or("").to_owned());
            manga.thumbnail_url = Some(image_attr(base, img));
        }
        mangas.push(manga);
    }
    let next = selector("nav[role=navigation] a[rel=next]")?;
    Ok(MangasPage {
        mangas,
        has_next_page: document.select(&next).next().is_some(),
    })
}

fn parse_rank(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let rows = selector("table > tbody > tr > td:nth-child(2) a")?;
    let mangas = document
        .select(&rows)
        .map(|element| SManga {
            url: without_domain(&abs_url(base, element, "href")),
            title: Some(jsoup_text(element)),
            ..SManga::default()
        })
        .collect();
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d") else {
        return 0;
    };
    local_midnight(date)
}

fn local_midnight(date: NaiveDate) -> i64 {
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn status_code(raw: Option<&str>) -> i32 {
    match raw.map(str::trim) {
        Some("连载中" | "連載中") => 1,
        Some("已完结" | "已完結") => 2,
        _ => 0,
    }
}

fn first_child(element: ElementRef<'_>) -> Option<ElementRef<'_>> {
    element.children().find_map(ElementRef::wrap)
}

fn parse_details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let card_selector = selector("div[data-flux-card]")?;
    let card = document
        .select(&card_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing details card".to_owned()))?;
    let heading = selector("div[data-flux-heading]")?;
    let title = card
        .select(&heading)
        .next()
        .map_or_else(String::new, jsoup_text);
    let cover_selector = selector("img.object-cover")?;
    let thumbnail_url = card
        .select(&cover_selector)
        .next()
        .map(|element| image_attr(base, element));
    let badge_selector = selector("div[data-flux-badge]")?;
    let status = status_code(
        card.select(&badge_selector)
            .next()
            .map(jsoup_text)
            .as_deref(),
    );
    let info_selector = selector("div[data-flux-badge] + div")?;
    let mut author = None;
    let mut genre = None;
    if let Some(info) = card.select(&info_selector).next() {
        let anchor = selector("a")?;
        author = first_child(info)
            .and_then(|element| element.select(&anchor).next())
            .map(jsoup_text);
        let texts: Vec<String> = info
            .children()
            .filter_map(ElementRef::wrap)
            .skip(2)
            .flat_map(|element| element.select(&anchor).map(jsoup_text))
            .collect();
        genre = Some(texts.join(", "));
    }
    let description_selector = selector("div[data-flux-badge] + div + div div[x-show=show]")?;
    let description = card
        .select(&description_selector)
        .next()
        .map(jsoup_text)
        .or_else(|| {
            let meta = selector("meta[name=description]").ok()?;
            document
                .select(&meta)
                .next()
                .and_then(|element| element.attr("content"))
                .map(str::to_owned)
        });
    Ok(SManga {
        title: Some(title),
        thumbnail_url,
        author,
        genre,
        description,
        status,
        initialized: true,
        ..SManga::default()
    })
}

#[derive(serde::Deserialize)]
struct Dto {
    id: i64,
    title: String,
}

fn note_of(element: ElementRef<'_>) -> String {
    first_child(element)
        .and_then(first_child)
        .map_or_else(String::new, jsoup_text)
}

fn parse_chapters(document: &Html) -> Result<Vec<SChapter>, SourceError> {
    let data_selector = selector("div[data-flux-card] + div div[x-data]")?;
    let data: Vec<ElementRef> = document.select(&data_selector).collect();
    let notes: Vec<String> = data.iter().map(|element| note_of(*element)).collect();
    let time_selector = selector("time[datetime]")?;
    let date_upload = parse_date(
        document
            .select(&time_selector)
            .next()
            .map(jsoup_text)
            .as_deref(),
    );
    let mut chapters = Vec::new();
    for (index, element) in data.iter().enumerate() {
        let raw = element.value().attr("x-data").unwrap_or("");
        let json = CHAPTER_RE
            .as_ref()
            .and_then(|regex| regex.captures(raw))
            .and_then(|captures| captures.get(1))
            .map(|matched| matched.as_str())
            .ok_or_else(|| SourceError::Other("missing chapter data".to_owned()))?;
        let parsed: Vec<Dto> =
            serde_json::from_str(json).map_err(|error| SourceError::Other(error.to_string()))?;
        let scanlator = notes.get(index).cloned().unwrap_or_default();
        chapters.extend(parsed.into_iter().map(|dto| SChapter {
            url: format!("/chapters/{}", dto.id),
            name: dto.title,
            scanlator: Some(scanlator.clone()),
            date_upload,
            ..SChapter::default()
        }));
    }
    Ok(chapters)
}

#[async_trait]
impl Source for Mycomic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = vec![Filter::Select {
            name: "排序".to_owned(),
            values: SORT_ENTRIES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        }];
        filters.extend(URI_FILTERS.iter().map(|filter| {
            Filter::Select {
                name: filter.name.to_owned(),
                values: filter
                    .entries
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            }
        }));
        Ok(filters)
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
            && let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.language.lock()
        {
            *guard = text;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let selections = [2, 0, 0, 0, 0, 0];
        self.search_page(page, "", &selections).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let selections = [1, 0, 0, 0, 0, 0];
        self.search_page(page, "", &selections).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut selections = [0i32; 6];
        for change in filters {
            if let Some(state) = change.select_state
                && let Ok(position) = usize::try_from(change.position)
                && let Some(slot) = selections.get_mut(position)
            {
                *slot = state;
            }
        }
        self.search_page(page, query, &selections).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_doc(Self::manga_url(&manga)).await?;
        let details = parse_details(&document, &base)?;
        let chapters = parse_chapters(&document)?;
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self.get_doc(Self::chapter_url(chapter)).await?;
        let images = selector("img[x-ref]")?;
        Ok(document
            .select(&images)
            .enumerate()
            .map(|(index, element)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_attr(&base, element)),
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
    fn builds_popular_url() {
        let url = build_search_url(BASE_URL, 1, "", &[2, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(url.as_str(), "https://mycomic.com/comics?sort=-views");
    }

    #[test]
    fn builds_rank_url_without_page() {
        let url = build_search_url(BASE_URL, 3, "ignored", &[3, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(url.as_str(), "https://mycomic.com/rank");
    }

    #[test]
    fn builds_search_url_with_filters_and_page() {
        let url = build_search_url(BASE_URL, 2, "love", &[0, 1, 26, 3, 0, 2]).unwrap();
        assert_eq!(
            url.as_str(),
            "https://mycomic.com/comics?q=love&filter%5Bcountry%5D=japan&filter%5Btag%5D=zhichang&filter%5Baudience%5D=qingnian&filter%5Bend%5D=1&page=2"
        );
    }

    #[test]
    fn parses_local_date() {
        let parsed = parse_date(Some("2025-01-01"));
        let expected = Local
            .with_ymd_and_hms(2025, 1, 1, 0, 0, 0)
            .single()
            .map_or(0, |datetime| datetime.timestamp_millis());
        assert_eq!(parsed, expected);
        assert_eq!(parse_date(Some("not a date")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn maps_status_badges() {
        assert_eq!(status_code(Some("已完結")), 2);
        assert_eq!(status_code(Some(" 連載中 ")), 1);
        assert_eq!(status_code(Some("unknown")), 0);
        assert_eq!(status_code(None), 0);
    }
}
