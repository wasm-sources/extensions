mod html;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, first, has_next_page, jsoup_text, selector, text_or_none};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://nadeshiko-shoten.jp";
const HIDE_LOCKED_PREF_KEY: &str = "hide_locked";
const PREFERRED_LANG_MESSAGE: &str =
    "java.lang.Exception: Log in via WebView and purchase this product to read.";

const SORTS: &[(&str, &str)] = &[("Newest", "date"), ("Oldest", "oldest"), ("Price", "price")];

const CATEGORIES: &[(&str, &str)] = &[
    ("All", ""),
    ("特集・キャンペーン", "99"),
    ("少年・青年", "1"),
    ("メンズコミック", "2"),
    ("雑誌", "30"),
    ("少女・女性", "3"),
    ("ボーイズラブ", "4"),
    ("ティーンズラブ", "5"),
    ("ガールズラブ", "8"),
    ("転生・異世界", "10"),
    ("アングラ・裏社会", "19"),
    ("ファンタジー", "25"),
    ("日常", "13"),
    ("ビジネス・ヒューマンドラマ", "11"),
    ("恋愛", "9"),
    ("TV・映画・アニメ・ゲーム", "12"),
    ("ギャグ・コメディ", "14"),
    ("スポーツ", "18"),
    ("作品集・短編集", "21"),
    ("サスペンス・ホラー", "16"),
    ("書き下ろし", "17"),
    ("4コママンガ", "22"),
    ("グルメ・芸術・趣味", "20"),
    ("時代・歴史・戦争", "23"),
    ("芸術", "27"),
    ("自然・風景・動物", "26"),
    ("写真集(男性タレント)", "29"),
];

static TRIAL_PREFIX_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^【期間限定[^】]*閲覧期限[^】]*】").ok());

pub struct Sugocomics {
    info: SourceInfo,
    net: Net,
    hide_locked: Mutex<bool>,
}

impl Sugocomics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let display_name = format!("Sugo Comics ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: 4_036_523_004_624_942_398,
                name: "Sugo Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            hide_locked: Mutex::new(false),
        }
    }

    fn base() -> Result<Url, SourceError> {
        Url::parse(BASE_URL).map_err(|error| SourceError::Other(format!("invalid url: {error}")))
    }

    async fn get_text(&self, url: String) -> Result<(String, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((response.text(), base))
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let (text, base) = self.get_text(url).await?;
        Ok((Html::parse_document(&text), base))
    }

    fn is_hide_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.is_hide_locked();
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF_KEY.to_owned()),
            title: Some("Hide Locked Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: false,
        }]
    }

    fn parse_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let items = selector("li.product_list-book-item")?;
        let id_selector = selector("input[name=product_id]")?;
        let title_selector = selector(".top-book-title")?;
        let cover_selector = selector("img.book_cover")?;
        let mangas = doc
            .select(&items)
            .map(|item| {
                let id = item
                    .select(&id_selector)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing product id".to_owned()))?;
                let title = item
                    .select(&title_selector)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing product title".to_owned()))?;
                let title = jsoup_text(title);
                Ok(SManga {
                    url: id.attr("value").unwrap_or_default().to_owned(),
                    title: Some(
                        title
                            .strip_suffix(" (無料)")
                            .map_or_else(|| title.clone(), str::to_owned),
                    ),
                    thumbnail_url: item
                        .select(&cover_selector)
                        .next()
                        .map(|img| abs_url(base, img, "src")),
                    ..SManga::default()
                })
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: has_next_page(doc),
        })
    }

    fn search_url(
        page: i32,
        query: &str,
        sort: Option<&str>,
        category: Option<&str>,
        free: bool,
    ) -> Result<Url, SourceError> {
        let mut params = Vec::new();
        params.push(("name", query));
        if let Some(value) = sort.filter(|value| !value.is_empty()) {
            params.push(("orderby", value));
        }
        if let Some(value) = category.filter(|value| !value.is_empty()) {
            params.push(("category_id", value));
        }
        if free {
            params.push(("free_type", "free"));
        }
        let page_number = page.to_string();
        params.push(("pageno", &page_number));
        Self::build_url("products/list.php", &params)
    }

    fn build_url(path: &str, params: &[(&str, &str)]) -> Result<Url, SourceError> {
        let mut url = Self::base()?;
        url.set_path(path);
        let query = params
            .iter()
            .map(|(key, value)| format!("{}={}", query_value(key), query_value(value)))
            .collect::<Vec<_>>()
            .join("&");
        url.set_query(Some(&query));
        Ok(url)
    }

    fn details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
        let items = selector("ul.product_details-main-content-list li")?;
        let name_selector = selector(".detail-name")?;
        let content_selector = selector(".detail-content")?;
        let mut info: Vec<(String, Option<String>)> = Vec::new();
        for item in doc.select(&items) {
            let name = item
                .select(&name_selector)
                .next()
                .ok_or_else(|| SourceError::Other("missing detail name".to_owned()))?;
            let content = item.select(&content_selector).next().and_then(text_or_none);
            info.push((jsoup_text(name), content));
        }
        let info = |key: &str| -> Option<String> {
            info.iter()
                .rev()
                .find(|(name, _)| name == key)
                .and_then(|(_, value)| value.clone())
        };
        let title = if let Some(title) = info("シリーズ") {
            title
        } else {
            let heading = first(doc.root_element(), "h1.product_details-title")?;
            jsoup_text(heading)
        };
        let author = info("著者").map(|author| {
            author
                .split('/')
                .map(author_name)
                .collect::<Vec<_>>()
                .join(", ")
        });
        let mut parts = Vec::new();
        if let Some(publisher) = info("出版社") {
            parts.push(format!("Publisher: {publisher}"));
        }
        if let Some(magazine) = info("掲載誌") {
            parts.push(format!("Magazine: {magazine}"));
        }
        if let Some(area) = doc
            .select(&selector("p.product_details-area-text")?)
            .next()
            .and_then(text_or_none)
        {
            parts.push(area);
        }
        let description = {
            let joined = parts.join("\n\n");
            (!joined.is_empty()).then_some(joined)
        };
        let genre = {
            let joined = [info("カテゴリー"), info("ジャンル")]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(", ");
            (!joined.is_empty()).then_some(joined)
        };
        Ok(SManga {
            url: manga.url.clone(),
            title: Some(title),
            author,
            artist: None,
            description,
            extra_info: [("Publisher", info("出版社")), ("Magazine", info("掲載誌"))]
                .into_iter()
                .filter_map(|(label, value)| {
                    value
                        .filter(|s| !s.trim().is_empty())
                        .map(|value| ext_common::api::ExtraInfo {
                            label: label.into(),
                            value,
                        })
                })
                .collect(),
            genres: genre
                .as_deref()
                .map_or_else(Vec::new, |s| s.split(", ").map(str::to_owned).collect()),
            genre,
            thumbnail_url: doc
                .select(&selector("img.product_details-main-content-img")?)
                .next()
                .map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        })
    }

    fn chapters(pages: &[Html], hide_locked: bool) -> Result<Vec<SChapter>, SourceError> {
        let items = selector("#product_details-series-list > li")?;
        let locked_selector = selector(".product_details-btn-box button[onclick*=reading]")?;
        let title_selector = selector("h2.product_details-series-title")?;
        let link_selector = selector("a.product_details-series-content-img-box")?;
        let base = Self::base()?;
        let mut chapters = Vec::new();
        for page in pages {
            for item in page.select(&items) {
                let is_locked = item.select(&locked_selector).next().is_none();
                if hide_locked && is_locked {
                    continue;
                }
                let title = item
                    .select(&title_selector)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
                let title = jsoup_text(title);
                let title = TRIAL_PREFIX_RE.as_ref().map_or_else(
                    || title.clone(),
                    |regex| regex.replace(&title, "").into_owned(),
                );
                let link = item
                    .select(&link_selector)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
                let href = abs_url(&base, link, "href");
                let parsed = Url::parse(&href)
                    .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
                let id = parsed
                    .query_pairs()
                    .find(|(key, _)| key == "product_id")
                    .map(|(_, value)| value.into_owned())
                    .ok_or_else(|| SourceError::Other("missing product id".to_owned()))?;
                chapters.push(SChapter {
                    url: id,
                    content_access: if is_locked {
                        ext_common::api::ContentAccess::Locked
                    } else {
                        ext_common::api::ContentAccess::Open
                    },
                    name: if is_locked {
                        format!("🔒 {title}")
                    } else {
                        title
                    },
                    ..SChapter::default()
                });
            }
        }
        chapters.reverse();
        Ok(chapters)
    }
}

fn author_name(part: &str) -> String {
    let before = part.split_once('（').map_or(part, |(name, _)| name);
    before
        .split_once('：')
        .map_or(before, |(_, rest)| rest)
        .trim()
        .to_owned()
}

fn query_value(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'*') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn sort_index(filters: &[FilterChange]) -> usize {
    filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < SORTS.len())
        .unwrap_or_default()
}

fn category_index(filters: &[FilterChange]) -> usize {
    filters
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < CATEGORIES.len())
        .unwrap_or_default()
}

fn free_checked(filters: &[FilterChange]) -> bool {
    filters
        .iter()
        .find(|change| change.position == 2)
        .and_then(|change| change.check_box_state)
        .unwrap_or(false)
}

#[async_trait]
impl Source for Sugocomics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort by".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Category".to_owned(),
                values: CATEGORIES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::CheckBox {
                name: "Free only".to_owned(),
                default: false,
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
            && let PrefValue::Bool(val) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = val;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(format!(
                "{BASE_URL}/products/list.php?mode=week_series_ranking&group_id=1"
            ))
            .await?;
        Self::parse_page(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::search_url(page, "", None, None, false)?;
        let (doc, base) = self.get_doc(url.into()).await?;
        Self::parse_page(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = SORTS
            .get(sort_index(filters))
            .ok_or_else(|| SourceError::Other("invalid SORTS index".to_owned()))?
            .1;
        let category = CATEGORIES
            .get(category_index(filters))
            .ok_or_else(|| SourceError::Other("invalid CATEGORIES index".to_owned()))?
            .1;
        let url = Self::search_url(
            page,
            query,
            Some(sort),
            Some(category),
            free_checked(filters),
        )?;
        let (doc, base) = self.get_doc(url.into()).await?;
        Self::parse_page(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series_url = Self::build_url(
            "products/detail.php",
            &[("product_id", &manga.url), ("disp_number", "500")],
        )?;
        let (first_text, base) = self.get_text(series_url.clone().into()).await?;
        let mut details = Self::details(&Html::parse_document(&first_text), &base, &manga)?;
        details.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let mut texts = vec![first_text];
        while texts
            .last()
            .is_some_and(|text| has_next_page(&Html::parse_document(text)))
        {
            let page_number = (texts.len() + 1).to_string();
            let page_url = Self::build_url(
                "products/detail.php",
                &[
                    ("product_id", &manga.url),
                    ("disp_number", "500"),
                    ("pageno", &page_number),
                ],
            )?;
            let (text, _) = self.get_text(page_url.into()).await?;
            texts.push(text);
        }
        let pages: Vec<Html> = texts
            .iter()
            .map(|text| Html::parse_document(text))
            .collect();
        let chapter_list = Self::chapters(&pages, self.is_hide_locked())?;
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url =
            manga.map(|manga| format!("{BASE_URL}/products/detail.php?product_id={}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                Some(format!(
                    "{BASE_URL}/products/reading.php?product_id={}",
                    chapter.url
                ))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{BASE_URL}/products/reading.php?product_id={}", chapter.url);
        let request = Request {
            method: "HEAD".to_owned(),
            url: chapter_url,
            headers: Vec::new(),
            body: None,
        };
        let response = self.net.send(request).await?;
        let viewer_url = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        if !viewer_url.query_pairs().any(|(key, _)| key == "cgi") {
            return Err(SourceError::Other(PREFERRED_LANG_MESSAGE.to_owned()));
        }
        Err(SourceError::Unsupported)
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
    fn author_names_drop_the_reading_and_role() {
        assert_eq!(author_name("真鍋昌平（著）"), "真鍋昌平");
        assert_eq!(author_name("原作者：山田太郎（やまだ）"), "山田太郎");
        assert_eq!(author_name(" 小林 立 "), "小林 立");
        assert_eq!(author_name("A/B"), "A/B");
    }

    #[test]
    fn search_urls_add_filters_in_order() {
        let url = Sugocomics::search_url(2, "love", Some("oldest"), Some("4"), true).unwrap();
        assert_eq!(
            url.as_str(),
            "https://nadeshiko-shoten.jp/products/list.php?name=love&orderby=oldest&category_id=4&free_type=free&pageno=2"
        );
        let url = Sugocomics::search_url(1, "", None, None, false).unwrap();
        assert_eq!(
            url.as_str(),
            "https://nadeshiko-shoten.jp/products/list.php?name=&pageno=1"
        );
    }

    #[test]
    fn query_values_encode_like_okhttp() {
        assert_eq!(query_value("/zzzz-missing"), "%2Fzzzz-missing");
        assert_eq!(query_value("季刊Ｓ"), "%E5%AD%A3%E5%88%8A%EF%BC%B3");
    }

    #[test]
    fn trial_prefixes_are_stripped() {
        let regex = TRIAL_PREFIX_RE.as_ref().unwrap();
        assert_eq!(
            regex.replace("【期間限定 2026/1/1 閲覧期限】お試し 1話", ""),
            "お試し 1話"
        );
        assert_eq!(regex.replace("通常 1話", ""), "通常 1話");
    }

    #[test]
    fn sort_and_category_states_clamp() {
        assert_eq!(sort_index(&[]), 0);
        assert_eq!(category_index(&[]), 0);
        assert!(!free_checked(&[]));
        let change = |position: i32, state: i32| FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        };
        assert_eq!(sort_index(&[change(0, 2)]), 2);
        assert_eq!(sort_index(&[change(0, 9)]), 0);
        assert_eq!(category_index(&[change(1, 4)]), 4);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
