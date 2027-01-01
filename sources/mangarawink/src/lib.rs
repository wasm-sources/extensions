mod date;
mod html;

use std::fmt::Write as _;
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

use crate::date::parse_relative_date;
use crate::html::{abs_url, markdown_description, strip_domain};

#[cfg(target_arch = "wasm32")]
mod wasm;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub const DEFAULT_BASE_URL: &str = "https://mangaraw.ink";
const SOURCE_ID: i64 = 3_854_652_698_619_054_740;
const SOURCE_NAME: &str = "Mangaraw.ink";
const OVERRIDE_BASE_URL_PREF: &str = "overrideBaseUrl";

const GENRES: &[&str] = &[
    "コメディ",
    "ファンタジー",
    "アクション",
    "ロマンス",
    "ドラマ",
    "青年",
    "少年",
    "冒険",
    "ギャグ・コメディ",
    "SF・ファンタジー",
    "アドベンチャー",
    "アクション・アドベンチャー",
    "ハーレム",
    "エッチ",
    "学園",
    "くらし・生活",
    "超自然的な",
    "ホラー",
    "フルカラー",
    "人生のひとこま",
    "学校生活",
    "神秘",
    "スポーツ",
    "成熟した",
    "異世界",
    "歴史的",
    "高校生",
    "バトル",
    "アニメ化",
    "メディア化",
    "Action",
    "Adventure",
    "Business",
    "Comedy",
    "Cooking",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Harem",
    "Horror",
    "Isekai",
    "Mecha",
    "Mystery",
    "Romance",
    "School",
    "Seinen",
];

const STATUSES: &[(&str, &str)] = &[("全て", ""), ("連載中", "0"), ("完結済み", "1")];
const SORTS: &[(&str, &str)] = &[
    ("最終更新", "-1"),
    ("最新", "15"),
    ("トップ", "10"),
    ("トップ月別", "11"),
    ("トップ週間", "12"),
    ("トップ日別", "13"),
    ("フォロー", "20"),
    ("章", "30"),
];
const SORT_DEFAULT: i32 = 2;

struct Settings {
    custom_base_url: Mutex<String>,
}

impl Settings {
    fn new() -> Self {
        Self {
            custom_base_url: Mutex::new(DEFAULT_BASE_URL.to_owned()),
        }
    }

    fn base_url(&self) -> String {
        self.custom_base_url
            .lock()
            .map_or_else(|_| DEFAULT_BASE_URL.to_owned(), |url| url.clone())
    }

    fn set(&self, position: usize, value: PrefValue) {
        let (0, PrefValue::Text(text)) = (position, value) else {
            return;
        };
        let next = if text.trim().is_empty() {
            Some(DEFAULT_BASE_URL.to_owned())
        } else {
            http_url(&text).map(|url| origin(&url))
        };
        if let Some(url) = next
            && let Ok(mut guard) = self.custom_base_url.lock()
        {
            *guard = url;
        }
    }

    fn preferences(&self) -> Vec<Preference> {
        let current = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some(OVERRIDE_BASE_URL_PREF.to_owned()),
            title: Some("Custom Base URL".to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some("Custom Base URL".to_owned()),
            dialog_message: Some("Leave blank to use the default URL.".to_owned()),
            text: None,
        }]
    }
}

fn http_url(value: &str) -> Option<Url> {
    let url = Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn origin(url: &Url) -> String {
    let mut out = format!("{}://{}", url.scheme(), url.host_str().unwrap_or_default());
    if let Some(port) = url.port() {
        out.push(':');
        out.push_str(&port.to_string());
    }
    out
}

struct Selectors {
    items: Selector,
    title_links: Selector,
    covers: Selector,
    page_links: Selector,
    active_pages: Selector,
    details: Selector,
    title: Selector,
    detail_cover: Selector,
    author: Selector,
    terms: Selector,
    story: Selector,
    alt_names: Selector,
    chapter_items: Selector,
    chapter_links: Selector,
    chapter_dates: Selector,
    page_images: Selector,
}

impl Selectors {
    fn parse(css: &str) -> Result<Selector, SourceError> {
        Selector::parse(css)
            .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
    }

    fn new() -> Result<Self, SourceError> {
        Ok(Self {
            items: Self::parse("ul.list_grid > li")?,
            title_links: Self::parse(".book_name a")?,
            covers: Self::parse(".book_avatar img")?,
            page_links: Self::parse(".page_redirect a")?,
            active_pages: Self::parse("p.active")?,
            details: Self::parse(".book_info")?,
            title: Self::parse("h1")?,
            detail_cover: Self::parse(".book_avatar img")?,
            author: Self::parse(".author .col-xs-9")?,
            terms: Self::parse(".list01 a")?,
            story: Self::parse(".story-detail-info p")?,
            alt_names: Self::parse(".other-name")?,
            chapter_items: Self::parse(".works-chapter-item")?,
            chapter_links: Self::parse(".name-chap a")?,
            chapter_dates: Self::parse(".time-chap")?,
            page_images: Self::parse(".page-chapter img")?,
        })
    }
}

pub struct Mangarawink {
    info: SourceInfo,
    settings: Settings,
    net: Net,
    now: Clock,
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split(|c: char| c.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if !(0x20..0x7f).contains(&byte) || b" \"'<>#&=".contains(&byte) {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

fn search_url(base_url: &str, page: i32, params: &[(&str, &str)]) -> String {
    let mut url = format!("{base_url}/search/manga?");
    for (key, value) in params {
        url.push_str(key);
        url.push('=');
        url.push_str(&encode_query(value));
        url.push('&');
    }
    url.push_str("page=");
    url.push_str(&page.to_string());
    url
}

fn select_state(filters: &[FilterChange], position: i32, fallback: usize) -> usize {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(fallback)
}

fn genre_value(state: usize) -> &'static str {
    if state == 0 {
        ""
    } else {
        GENRES.get(state - 1).copied().unwrap_or("")
    }
}

fn option_value(options: &'static [(&'static str, &'static str)], state: usize) -> &'static str {
    options.get(state).map_or("", |(_, value)| *value)
}

impl Mangarawink {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            settings: Settings::new(),
            net,
            now,
        }
    }

    fn base_url(&self) -> String {
        self.settings.base_url()
    }

    fn manga_url(&self, manga: &SManga) -> String {
        if manga.url.starts_with("http") {
            manga.url.clone()
        } else {
            format!("{}{}", self.base_url(), manga.url)
        }
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        if chapter.url.starts_with("http") {
            chapter.url.clone()
        } else {
            format!("{}{}", self.base_url(), chapter.url)
        }
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
        Ok((document, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn manga_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(&url).await?;
        let selectors = Selectors::new()?;
        parse_cards(&document, &base, &selectors)
    }

    fn parse_details(
        document: &Html,
        selectors: &Selectors,
        manga_url: &str,
        base: &Url,
    ) -> Result<SManga, SourceError> {
        let info = document
            .select(&selectors.details)
            .next()
            .ok_or_else(|| SourceError::Other("Missing .book_info".to_owned()))?;
        let title = info
            .select(&selectors.title)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("Missing manga title".to_owned()))?;
        let thumbnail_url = info
            .select(&selectors.detail_cover)
            .next()
            .map(|img| abs_url(base, img, "src"));
        let author = info
            .select(&selectors.author)
            .next()
            .map(jsoup_text)
            .filter(|author| author != "更新中")
            .map(|author| {
                author
                    .split(',')
                    .map(str::trim)
                    .collect::<Vec<_>>()
                    .join(", ")
            });
        let genre: String = info
            .select(&selectors.terms)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", ");
        let genre = (!genre.is_empty()).then_some(genre);
        let plot = document
            .select(&selectors.story)
            .map(jsoup_text)
            .filter(|text| !text.is_empty() && !text.ends_with("Raw free"))
            .collect::<Vec<_>>()
            .join("\n\n");
        let alt_titles: Vec<String> = info
            .select(&selectors.alt_names)
            .next()
            .map(jsoup_text)
            .map_or_else(Vec::new, |text| {
                text.split(',')
                    .map(str::trim)
                    .filter(|alt| *alt != title.as_str())
                    .map(str::to_owned)
                    .collect()
            });
        Ok(SManga {
            url: manga_url.to_owned(),
            title: Some(title),
            thumbnail_url,
            author,
            genre,
            description: markdown_description(Some(&plot), &alt_titles),
            alt_titles,
            ..SManga::default()
        })
    }

    fn parse_chapters(
        &self,
        document: &Html,
        selectors: &Selectors,
        base: &Url,
    ) -> Result<Vec<SChapter>, SourceError> {
        let now = (self.now)();
        let mut chapters = Vec::new();
        for element in document.select(&selectors.chapter_items) {
            let link = element
                .select(&selectors.chapter_links)
                .next()
                .ok_or_else(|| SourceError::Other("Missing chapter link".to_owned()))?;
            let date = element
                .select(&selectors.chapter_dates)
                .next()
                .map(jsoup_text);
            chapters.push(SChapter {
                url: strip_domain(&abs_url(base, link, "href")),
                name: jsoup_text(link),
                date_upload: parse_relative_date(date.as_deref(), now),
                ..SChapter::default()
            });
        }
        Ok(chapters)
    }
}

fn parse_cards(
    document: &Html,
    base: &Url,
    selectors: &Selectors,
) -> Result<MangasPage, SourceError> {
    let mut mangas = Vec::new();
    for item in document.select(&selectors.items) {
        let link = item
            .select(&selectors.title_links)
            .next()
            .ok_or_else(|| SourceError::Other("Missing .book_name a".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(link)),
            thumbnail_url: item
                .select(&selectors.covers)
                .next()
                .map(|img| abs_url(base, img, "data-original")),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(document, selectors),
    })
}

fn has_next_page(document: &Html, selectors: &Selectors) -> bool {
    for link in document.select(&selectors.page_links) {
        if link.select(&selectors.active_pages).next().is_none() {
            continue;
        }
        return link
            .next_siblings()
            .filter_map(ElementRef::wrap)
            .any(|sibling| sibling.value().name() == "a");
    }
    false
}

#[async_trait]
impl Source for Mangarawink {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "ジャンル".to_owned(),
                values: std::iter::once("全てのジャンル".to_owned())
                    .chain(GENRES.iter().map(|genre| (*genre).to_owned()))
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "状態".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "並び替え".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: SORT_DEFAULT,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.settings.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.settings.set(position, value);
        Ok(self.settings.preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = search_url(&self.base_url(), page, &[("sort", "10")]);
        self.manga_list(url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = search_url(&self.base_url(), page, &[("sort", "-1")]);
        self.manga_list(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genre = genre_value(select_state(filters, 0, 0));
        let status = option_value(STATUSES, select_state(filters, 1, 0));
        let sort_state = select_state(filters, 2, usize::try_from(SORT_DEFAULT).unwrap_or(0));
        let sort = option_value(SORTS, sort_state);
        let mut params: Vec<(&str, &str)> = Vec::new();
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            params.push(("keyword", trimmed));
        }
        if !genre.is_empty() {
            params.push(("genre", genre));
        }
        if !status.is_empty() {
            params.push(("status", status));
        }
        if !sort.is_empty() {
            params.push(("sort", sort));
        }
        let url = search_url(&self.base_url(), page, &params);
        self.manga_list(url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_document(&self.manga_url(&manga)).await?;
        let selectors = Selectors::new()?;
        let mut updated = Self::parse_details(&document, &selectors, &manga.url, &base)?;
        updated.initialized = true;
        let chapters = self.parse_chapters(&document, &selectors, &base)?;
        Ok(MangaUpdate {
            manga: updated,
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
            manga.map(|manga| self.manga_url(manga)),
            chapters
                .iter()
                .map(|chapter| Some(self.chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self.get_document(&self.chapter_url(chapter)).await?;
        let selectors = Selectors::new()?;
        Ok(document
            .select(&selectors.page_images)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "data-original")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))?;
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
    fn query_encoding_matches_okhttp() {
        assert_eq!(encode_query("love"), "love");
        assert_eq!(encode_query("a b"), "a%20b");
        assert_eq!(
            encode_query("SF・ファンタジー"),
            "SF%E3%83%BB%E3%83%95%E3%82%A1%E3%83%B3%E3%82%BF%E3%82%B8%E3%83%BC"
        );
    }

    #[test]
    fn search_urls_put_the_page_last() {
        assert_eq!(
            search_url(DEFAULT_BASE_URL, 1, &[("sort", "10")]),
            "https://mangaraw.ink/search/manga?sort=10&page=1"
        );
        assert_eq!(
            search_url(DEFAULT_BASE_URL, 2, &[("keyword", "love"), ("sort", "10")]),
            "https://mangaraw.ink/search/manga?keyword=love&sort=10&page=2"
        );
        assert_eq!(
            search_url(DEFAULT_BASE_URL, 1, &[("genre", "Comedy"), ("sort", "10")]),
            "https://mangaraw.ink/search/manga?genre=Comedy&sort=10&page=1"
        );
    }

    #[test]
    fn genre_states_map_to_option_values() {
        assert_eq!(genre_value(0), "");
        assert_eq!(genre_value(1), "コメディ");
        assert_eq!(genre_value(GENRES.len()), "Seinen");
        assert_eq!(genre_value(GENRES.len() + 1), "");
    }

    #[test]
    fn sorts_and_statuses_map_to_option_values() {
        assert_eq!(option_value(STATUSES, 0), "");
        assert_eq!(option_value(STATUSES, 1), "0");
        assert_eq!(option_value(STATUSES, 2), "1");
        assert_eq!(
            option_value(SORTS, usize::try_from(SORT_DEFAULT).unwrap_or(0)),
            "10"
        );
        assert_eq!(option_value(SORTS, 0), "-1");
    }

    #[test]
    fn custom_urls_are_sanitized_to_their_origin() {
        let settings = Settings::new();
        assert_eq!(settings.base_url(), DEFAULT_BASE_URL);
        settings.set(
            0,
            PrefValue::Text("https://mirror.example:8443/manga/a".to_owned()),
        );
        assert_eq!(settings.base_url(), "https://mirror.example:8443");
        settings.set(0, PrefValue::Text("  ".to_owned()));
        assert_eq!(settings.base_url(), DEFAULT_BASE_URL);
    }
}
