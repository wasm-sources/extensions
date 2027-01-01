#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::NaiveDate;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://mangarawjp.net";
const SOURCE_ID: i64 = 3_036_990_057_284_261_953;
const OVERRIDE_BASE_URL_PREF: &str = "overrideBaseUrl";

const SORTS: &[(&str, &str)] = &[
    ("最も多くのビュー", "views"),
    ("最新", "lastest"),
    ("A-Z", "name"),
];

const GENRES: &[(&str, &str)] = &[
    ("すべて", ""),
    ("ドラマ", "drama"),
    ("ファンタジー", "fantasy"),
    ("アクション", "action"),
    ("メカ", "mecha"),
    ("オルタナティブワールド", "alternative-world"),
    ("神秘", "mystery"),
    ("アダルト", "adult"),
    ("ワンショット", "one-shot"),
    ("アニメ", "anime"),
    ("心理的", "psychological"),
    ("コメディ", "comedy"),
    ("ロマンス", "romance"),
    ("漫画", "comic"),
    ("学校生活", "school-life"),
    ("同人誌", "doujinshi"),
    ("SF", "sci-fi"),
    ("青年", "seinen"),
    ("エッチ", "ecchi"),
    ("少女", "Shoujo"),
    ("少女愛 (shojou-ai)", "shojou-ai"),
    ("少女愛 (shoujo-ai)", "shoujo-ai"),
    ("ジェンダーベンダー", "Gender-Bender"),
    ("少年", "Shounen"),
    ("ハーレム", "Harem"),
    ("少年愛", "shounen-ai"),
    ("歴史的", "historical"),
    ("人生のひとこま", "slice-of-life"),
    ("ホラー", "Horror"),
    ("汚い", "Smut"),
    ("じょうせい", "Josei"),
    ("スポーツ", "Sports"),
    ("ライブアクション", "live-action"),
    ("超自然的な", "supernatural"),
    ("マンファ", "Manhua"),
    ("悲劇", "Tragedy"),
    ("医学", "Medical"),
    ("冒険", "Adventure"),
    ("武道 (Martial-art)", "Martial-art"),
    ("武道 (martial-arts)", "martial-arts"),
    ("やおい", "Yaoi"),
    ("成熟した", "Mature"),
    ("異世界", "Isekai"),
    ("魔法", "Magic"),
    ("ロリコン", "Lolicon"),
    ("食べ物", "Food"),
    ("ゲーム", "Game"),
    ("戦争", "War"),
    ("エルフ", "Elves"),
    ("百合", "yuri"),
    ("ショタコン", "shotacon"),
    ("SMARTOON", "SMARTOON"),
    ("フルカラー", "full-color"),
];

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

pub struct MangaRawJP {
    info: SourceInfo,
    settings: Settings,
    net: Net,
}

impl MangaRawJP {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaRawJP".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("MangaRawJP ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            settings: Settings::new(),
            net,
        }
    }

    fn base_url(&self) -> String {
        self.settings.base_url()
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.base_url(), chapter.url)
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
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
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split(|c: char| c.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn doc_base_url(document: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(base_sel) = Selector::parse("base[href]")
        && let Some(base) = document.select(&base_sel).next()
        && let Some(href) = base.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn resolve_url(base: &Url, value: &str) -> String {
    if value.starts_with("//") {
        return format!("{}:{value}", base.scheme());
    }
    base.join(value).map_or_default(Into::into)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => resolve_url(base, value),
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

fn escape_markdown(text: &str) -> String {
    let indented = text
        .lines()
        .map(|line| line.trim_start_matches([' ', '\t']))
        .collect::<Vec<_>>()
        .join("\n");
    let mut escaped = String::new();
    for ch in indented.chars() {
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    let mut remaining = escaped.matches('`').count();
    let mut out = String::with_capacity(escaped.len());
    for ch in escaped.chars() {
        if ch == '`' {
            remaining -= 1;
            if remaining > 0 {
                out.push('\\');
            }
        }
        out.push(ch);
    }
    out
}

fn markdown_description(plot: Option<String>, alt_titles: &[String]) -> Option<String> {
    let mut sections = Vec::new();
    if let Some(plot) = plot.filter(|plot| !plot.trim().is_empty()) {
        sections.push(escape_markdown(plot.trim()));
    }
    let titles = alt_titles
        .iter()
        .map(|title| title.trim())
        .filter(|title| !title.is_empty())
        .map(|title| format!("- {}", escape_markdown(title)))
        .collect::<Vec<_>>();
    if !titles.is_empty() {
        sections.push(format!("**Alternative Names:**\n{}", titles.join("\n")));
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

fn format_date(text: Option<&str>) -> i64 {
    text.map(str::trim)
        .filter(|text| !text.is_empty())
        .and_then(|text| NaiveDate::parse_from_str(text, "%d-%m-%Y").ok())
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map_or(0, |midnight| {
            midnight.and_utc().timestamp_millis() - 9 * 3_600_000
        })
}

fn select_state(filters: &[FilterChange], position: i32, fallback: usize) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(fallback)
}

#[must_use]
pub fn encode_query_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(*byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[must_use]
pub fn list_url(base_url: &str, page: i32, sort: &str, query: &str) -> String {
    let mut url = format!("{base_url}/list-manga/{page}?");
    if !query.is_empty() {
        url.push_str("search=");
        url.push_str(&encode_query_component(query));
        url.push('&');
    }
    url.push_str("order_by=");
    url.push_str(sort);
    url
}

#[must_use]
pub fn genre_url(base_url: &str, page: i32, sort: &str, genre: &str) -> String {
    format!("{base_url}/manga-list/{genre}/{page}?order_by={sort}")
}

fn parse_cards(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let units = selector(".original .unit")?;
    let info_link = selector(".info > a")?;
    let poster = selector(".poster img")?;
    let next = selector(".pagination a[rel=next]")?;
    let mut mangas = Vec::new();
    for unit in document.select(&units) {
        let link = unit
            .select(&info_link)
            .next()
            .ok_or_else(|| SourceError::Other("missing .info > a".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(link)),
            thumbnail_url: unit
                .select(&poster)
                .next()
                .map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: document.select(&next).next().is_some(),
    })
}

fn apply_details(manga: &mut SManga, document: &Html, base: &Url) -> Result<(), SourceError> {
    let detail = document
        .select(&selector(".manga-detail .info")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing .manga-detail .info".to_owned()))?;
    let title = detail
        .select(&selector("h1")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing h1".to_owned()))?;
    manga.title = Some(title);
    manga.thumbnail_url = document
        .select(&selector(".manga-detail .poster img")?)
        .next()
        .map(|img| abs_url(base, img, "src"));
    let genre = document
        .select(&selector(".manga-detail .meta a[href*='/manga-list/']")?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    manga.genre = (!genre.is_empty()).then_some(genre);
    manga.status = detail
        .children()
        .filter_map(ElementRef::wrap)
        .find(|child| child.value().name() == "p")
        .map(jsoup_text)
        .map_or(0, |text| match text.as_str() {
            "放送中" => 1,
            "完了" => 2,
            _ => 0,
        });
    let plot = detail
        .select(&selector(".description")?)
        .next()
        .map(jsoup_text);
    let alt = detail
        .select(&selector("h6")?)
        .next()
        .map(jsoup_text)
        .map_or_else(Vec::new, |text| {
            let mut seen = HashSet::new();
            text.split(',')
                .map(str::trim)
                .filter(|title| !title.is_empty() && *title != title_of(manga))
                .filter(|title| seen.insert((*title).to_owned()))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        });
    manga.description = markdown_description(plot, &alt);
    manga.alt_titles = alt;
    manga.initialized = true;
    Ok(())
}

fn title_of(manga: &SManga) -> &str {
    manga.title.as_deref().unwrap_or_default()
}

fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let links = selector(".m-list li.item a")?;
    let spans = selector("span")?;
    let mut chapters = Vec::new();
    for link in document.select(&links) {
        let name = link
            .select(&spans)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
        let date = link.select(&spans).nth(1).map(jsoup_text);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            date_upload: format_date(date.as_deref()),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

#[async_trait]
impl Source for MangaRawJP {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "並び替え".to_owned(),
                values: SORTS.iter().map(|sort| sort.0.to_owned()).collect(),
                default: 0,
            },
            Filter::Header {
                name: "ジャンルはキーワード検索では無視されます".to_owned(),
            },
            Filter::Select {
                name: "ジャンル".to_owned(),
                values: GENRES.iter().map(|genre| genre.0.to_owned()).collect(),
                default: 0,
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
        let url = list_url(&self.base_url(), page, "views", "");
        let (document, base) = self.get_document(&url).await?;
        parse_cards(&document, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = list_url(&self.base_url(), page, "lastest", "");
        let (document, base) = self.get_document(&url).await?;
        parse_cards(&document, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = SORTS
            .get(select_state(filters, 0, 0))
            .map_or("views", |sort| sort.1);
        let genre = GENRES
            .get(select_state(filters, 2, 0))
            .map_or("", |genre| genre.1);
        let base_url = self.base_url();
        let url = if query.trim().is_empty() && !genre.is_empty() {
            genre_url(&base_url, page, sort, genre)
        } else {
            list_url(&base_url, page, sort, query.trim())
        };
        let (document, base) = self.get_document(&url).await?;
        parse_cards(&document, &base)
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_document(&self.manga_url(&manga)).await?;
        apply_details(&mut manga, &document, &base)?;
        let chapters = parse_chapters(&document, &base)?;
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
        Ok(document
            .select(&selector(".ImageGallery img[data-original]")?)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_urls_match_the_site_parameters() {
        assert_eq!(
            list_url("https://mangarawjp.net", 1, "views", ""),
            "https://mangarawjp.net/list-manga/1?order_by=views"
        );
        assert_eq!(
            list_url("https://mangarawjp.net", 2, "name", "a b"),
            "https://mangarawjp.net/list-manga/2?search=a%20b&order_by=name"
        );
        assert_eq!(
            genre_url("https://mangarawjp.net", 1, "lastest", "sci-fi"),
            "https://mangarawjp.net/manga-list/sci-fi/1?order_by=lastest"
        );
    }

    #[test]
    fn dates_are_the_start_of_the_tokyo_day() {
        assert_eq!(format_date(Some("01-12-2026")), 1_796_050_800_000);
        assert_eq!(format_date(Some("bad")), 0);
        assert_eq!(format_date(None), 0);
    }

    #[test]
    fn descriptions_escape_markdown_and_list_alternative_names() {
        let description = markdown_description(
            Some("A [plot] with *stars*".to_owned()),
            &["Bluelock".to_owned(), String::new()],
        );
        assert_eq!(
            description.as_deref(),
            Some("A \\[plot\\] with \\*stars\\*\n\n**Alternative Names:**\n- Bluelock")
        );
    }

    #[test]
    fn custom_urls_are_sanitized_to_their_origin() {
        let settings = Settings::new();
        settings.set(
            0,
            PrefValue::Text("https://mirror.example:443/manga/a".to_owned()),
        );
        assert_eq!(settings.base_url(), "https://mirror.example");
        settings.set(0, PrefValue::Text("  ".to_owned()));
        assert_eq!(settings.base_url(), DEFAULT_BASE_URL);
        settings.set(0, PrefValue::Text("ftp://bad.example".to_owned()));
        assert_eq!(settings.base_url(), DEFAULT_BASE_URL);
    }
}
