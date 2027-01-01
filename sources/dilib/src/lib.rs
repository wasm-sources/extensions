#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://dilib.vn";
const SOURCE_ID: i64 = 4_436_086_462_808_946_847;
const SEARCH_PATH: &str = "/search.php";
const BOOK_TYPE: &str = "5";
const POPULAR_ORDER: &str = "5";
const DEFAULT_ORDER: &str = "1";
const OVERRIDE_BASE_URL_PREF: &str = "overrideBaseUrl";
const CUSTOM_URL_TITLE: &str = "Tên miền tự chọn";
const CUSTOM_URL_DIALOG_MESSAGE: &str = "Bỏ trống để sử dụng giá trị mặc định";

const CATEGORIES: &[(&str, &str)] = &[
    ("All", ""),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
    ("Manhwa", "manhwa"),
    ("Action", "action"),
    ("Adventure", "adventure"),
    ("Comedy", "comedy"),
    ("Fantasy", "fantasy"),
    ("Shounen", "shounen"),
    ("Shoujo", "shoujo"),
    ("Supernatural", "supernatural"),
    ("Sci-Fi", "sci-fi"),
    ("Martial Arts", "martial-arts"),
    ("Seinen", "seinen"),
    ("Drama", "drama"),
    ("Mystery", "mystery"),
    ("Cooking", "cooking"),
    ("Harem", "harem"),
    ("Romance", "romance"),
    ("School Life", "school-life"),
    ("Historical", "historical"),
    ("Psychological", "psychological"),
    ("Tragedy", "tragedy"),
    ("Truyện Màu", "truyen-mau"),
    ("Horror", "horror"),
    ("Slice Of Life", "slice-of-life"),
    ("Adult (18+)", "adult-18"),
    ("Sports", "sports"),
    ("Ecchi", "ecchi"),
    ("Webtoon", "webtoon"),
    ("Mature", "mature"),
    ("Tu Tiên", "tu-tien"),
    ("Vampire", "vampire"),
    ("Josei", "josei"),
    ("Xuyên Không", "xuyen-khong"),
    ("Magic", "magic"),
    ("Monsters", "monsters"),
    ("Hệ Thống", "he-thong"),
    ("Thriller", "thriller"),
];

const SORTS: &[(&str, &str)] = &[
    ("Lượt Xem Cao -> Thấp", "1"),
    ("Lượt Xem Thấp -> Cao", "2"),
    ("Thời Lượng Dài -> Ngắn", "3"),
    ("Thời Lượng Ngắn -> Dài", "4"),
    ("Đang Là Xu Hướng", "5"),
];

pub struct Dilib {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    base_url: Mutex<String>,
}

impl Dilib {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Dilib".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Dilib ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            base_url: Mutex::new(BASE_URL.to_owned()),
        }
    }

    fn current_base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| BASE_URL.to_owned(), |base| base.clone())
    }

    async fn get_doc(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn fetch_to_file(
        &self,
        url: &str,
        referer: Option<&str>,
    ) -> Result<Fetched, SourceError> {
        let mut request = Request::get(url);
        if let Some(referer) = referer {
            request = request.header("Referer", referer);
        }
        Ok(self.net.send(request).await?.success()?.into_fetched())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.current_base_url();
        vec![Preference::EditTextPreference {
            key: Some(OVERRIDE_BASE_URL_PREF.to_owned()),
            title: Some(CUSTOM_URL_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(BASE_URL.to_owned()),
            dialog_title: Some(CUSTOM_URL_TITLE.to_owned()),
            dialog_message: Some(CUSTOM_URL_DIALOG_MESSAGE.to_owned()),
            text: None,
        }]
    }

    fn manga_url(base: &str, manga: &SManga) -> String {
        format!("{base}{}", manga.url)
    }

    fn chapter_url(base: &str, chapter: &SChapter) -> String {
        format!("{base}{}", chapter.url)
    }
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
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

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn doc_base_url(response_url: &str) -> Result<Url, SourceError> {
    Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))
}

fn contains_text<'a>(
    doc: &'a Html,
    css: &str,
    needle: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    let sel = parse_selector(css)?;
    let needle = needle.to_lowercase();
    Ok(doc
        .select(&sel)
        .find(|el| jsoup_text(*el).to_lowercase().contains(&needle)))
}

fn encode(part: &str) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    for byte in part.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn selected<'a>(changes: &[FilterChange], position: i32, options: &'a [(&str, &str)]) -> &'a str {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|state| options.get(state))
        .map_or("", |(_, value)| *value)
}

fn search_url(base: &str, page: i32, query: &str, changes: &[FilterChange]) -> String {
    let main = selected(changes, 0, CATEGORIES);
    let sub = selected(changes, 1, CATEGORIES);
    let order = {
        let value = selected(changes, 2, SORTS);
        if value.is_empty() {
            DEFAULT_ORDER
        } else {
            value
        }
    };
    let author = changes
        .iter()
        .find(|change| change.position == 3)
        .and_then(|change| change.text_state.as_deref())
        .unwrap_or("")
        .trim()
        .to_owned();
    let mut pairs = vec![format!("page={page}")];
    if !query.trim().is_empty() {
        pairs.push(format!("find={}", encode(query)));
    }
    if !main.is_empty() {
        pairs.push(format!("chinh={}", encode(main)));
    }
    if !sub.is_empty() {
        pairs.push(format!("phu={}", encode(sub)));
    }
    if !author.is_empty() {
        pairs.push(format!("author={}", encode(&author)));
    }
    pairs.push(format!("media={BOOK_TYPE}"));
    if order != DEFAULT_ORDER {
        pairs.push(format!("sort={}", encode(order)));
    }
    format!("{base}{SEARCH_PATH}?{}", pairs.join("&"))
}

fn normalize_image_url(url: &str) -> String {
    if url.starts_with("//") {
        format!("https:{url}")
    } else {
        url.to_owned()
    }
}

fn parse_browse(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let product_sel = parse_selector("div.products.row > div.type-product")?;
    let link_sel = parse_selector(".block_product_thumbnail a, .block_product_content a")?;
    let title_sel = parse_selector(".block_product_content a")?;
    let image_sel = parse_selector(".block_product_thumbnail img")?;
    let next_sel = parse_selector(".woocommerce-pagination a.pagecurrent ~ span a")?;
    let mut mangas = Vec::new();
    for element in doc.select(&product_sel) {
        let Some(link) = element.select(&link_sel).next() else {
            continue;
        };
        let Some(title) = element.select(&title_sel).next().map(jsoup_text) else {
            continue;
        };
        let href = abs_url(base, link, "href");
        let thumbnail = element.select(&image_sel).next().map(|img| {
            let data_src = abs_url(base, img, "data-src");
            if data_src.is_empty() {
                abs_url(base, img, "src")
            } else {
                data_src
            }
        });
        let url =
            Url::parse(&href).map_or_else(|_| href.clone(), |parsed| parsed.path().to_owned());
        mangas.push(SManga {
            url,
            title: Some(title),
            thumbnail_url: thumbnail,
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

fn parse_status(status_text: Option<&str>) -> i32 {
    match status_text {
        None => 0,
        Some(text) => {
            let lower = text.to_lowercase();
            if lower.contains("đang cập nhật") {
                1
            } else if lower.contains("hoàn thành") {
                2
            } else {
                0
            }
        }
    }
}

fn parse_details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("div#primary h1")?;
    let thumbnail_sel = parse_selector("div#primary .size-shop_catalog img")?;
    let genre_sel = parse_selector("fieldset#pdf a.button2")?;
    let author_sel = parse_selector("div#primary h1 + p")?;
    let subtitle_sel = parse_selector("div#content h2")?;
    let intro_sel = parse_selector("div#content h2 + p")?;

    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let thumbnail_url = doc
        .select(&thumbnail_sel)
        .next()
        .map(|img| normalize_image_url(&abs_url(base, img, "src")));
    let genre = doc
        .select(&genre_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let author = doc.select(&author_sel).next().map(jsoup_text);
    let subtitle = doc.select(&subtitle_sel).next().map(jsoup_text);
    let intro = doc.select(&intro_sel).next().map(jsoup_text);
    let update_time = contains_text(doc, "p", "Cập nhật lúc")?
        .map(|el| format!("Cập nhật lúc: {}", own_text(el)));
    let description = [update_time, subtitle, intro]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n\n");
    let status = contains_text(doc, "p", "Tình trạng")?
        .map(|el| own_text(el))
        .as_deref()
        .map_or(0, |text| parse_status(Some(text)));
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        thumbnail_url,
        artist: None,
        author,
        description: (!description.is_empty()).then_some(description),
        genre: (!genre.is_empty()).then_some(genre),
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn read_button_url(doc: &Html, base: &Url) -> Result<String, SourceError> {
    let read_sel = parse_selector("a.button1[href*=-chap-]")?;
    let read_button = match doc.select(&read_sel).next() {
        Some(button) => Some(button),
        None => contains_text(doc, "a", "Đọc Truyện")?,
    };
    Ok(read_button.map_or_else(String::new, |button| abs_url(base, button, "href")))
}

fn parse_chapter_options(
    doc: &Html,
    base_chapter_path: &str,
) -> Result<Vec<SChapter>, SourceError> {
    let option_sel = parse_selector("select option")?;
    let mut chapters: Vec<SChapter> = Vec::new();
    for option in doc.select(&option_sel) {
        let value = option.attr("value").unwrap_or("");
        if !value.to_lowercase().contains("-chap-") {
            continue;
        }
        let url = format!("{base_chapter_path}{value}.html");
        let path = Url::parse(&url).map_or_else(|_| url.clone(), |parsed| parsed.path().to_owned());
        if chapters.iter().any(|chapter| chapter.url == path) {
            continue;
        }
        chapters.push(SChapter {
            url: path,
            name: jsoup_text(option),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

fn sanitize_custom_url(input: &str, default_url: &str) -> Option<String> {
    if input.trim().is_empty() {
        return Some(default_url.to_owned());
    }
    let parsed = Url::parse(input).ok()?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = parsed.host_str()?;
    let default_port = if scheme == "https" { 443 } else { 80 };
    let port = match parsed.port() {
        Some(port) if port != default_port => format!(":{port}"),
        _ => String::new(),
    };
    Some(format!("{scheme}://{host}{port}"))
}

#[async_trait]
impl Source for Dilib {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let values = |options: &[(&str, &str)]| -> Vec<String> {
            options
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect()
        };
        Ok(vec![
            Filter::Select {
                name: "Nhóm chính".to_owned(),
                values: values(CATEGORIES),
                default: 0,
            },
            Filter::Select {
                name: "Nhóm phụ".to_owned(),
                values: values(CATEGORIES),
                default: 0,
            },
            Filter::Select {
                name: "Sắp xếp".to_owned(),
                values: values(SORTS),
                default: 0,
            },
            Filter::Text {
                name: "Lọc theo tác giả".to_owned(),
                default: String::new(),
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
            && let PrefValue::Text(text) = value
            && let Some(sanitized) = sanitize_custom_url(&text, BASE_URL)
            && let Ok(mut base) = self.base_url.lock()
        {
            *base = sanitized;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let base = self.current_base_url();
        let url = format!("{base}{SEARCH_PATH}?page={page}&media={BOOK_TYPE}&sort={POPULAR_ORDER}");
        let doc = self.get_doc(url.clone()).await?;
        parse_browse(&doc, &doc_base_url(&url)?)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.popular(page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let base = self.current_base_url();
        let url = search_url(&base, page, query, filters);
        let doc = self.get_doc(url.clone()).await?;
        parse_browse(&doc, &doc_base_url(&url)?)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let base = self.current_base_url();
        let url = Self::manga_url(&base, &manga);
        let (details, read_url) = {
            let doc = self.get_doc(url.clone()).await?;
            let response_url = doc_base_url(&url)?;
            (
                parse_details(&doc, &response_url, &manga)?,
                read_button_url(&doc, &response_url)?,
            )
        };
        let updated = if fetch_chapters && !read_url.is_empty() {
            let base_chapter_path = read_url
                .split_once("-chap-")
                .map_or_else(|| read_url.clone(), |(head, _)| head.to_owned());
            let chapter_doc = self.get_doc(read_url).await?;
            parse_chapter_options(&chapter_doc, &base_chapter_path)?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: updated,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.current_base_url();
        let manga_url = manga.map(|manga| Self::manga_url(&base, manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(&base, chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base = self.current_base_url();
        let chapter_url = Self::chapter_url(&base, chapter);
        let doc = self.get_doc(chapter_url.clone()).await?;
        let response_url = doc_base_url(&chapter_url)?;
        let image_sel = parse_selector("div#primary > img.border")?;
        let mut pages: Vec<Page> = Vec::new();
        for (index, element) in doc.select(&image_sel).enumerate() {
            let data_src = abs_url(&response_url, element, "data-src");
            let image_url = if data_src.is_empty() {
                abs_url(&response_url, element, "src")
            } else {
                data_src
            }
            .replace('\r', "");
            if image_url.is_empty() {
                continue;
            }
            if pages
                .iter()
                .any(|page| page.image_url.as_deref() == Some(image_url.as_str()))
            {
                continue;
            }
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: chapter_url.clone(),
                image_url: Some(image_url),
                music_key: None,
            });
        }
        Ok(pages)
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_to_file(&url, Some(&page.url)).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url, None).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_matches_the_extension() {
        let source = Dilib::new("vi", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert!(source.info().is_configurable);
        assert_eq!(source.info().display_name, "Dilib (VI)");
    }

    #[test]
    fn search_urls_follow_the_original() {
        let base = "https://dilib.vn";
        assert_eq!(
            search_url(base, 1, "", &[]),
            "https://dilib.vn/search.php?page=1&media=5"
        );
        assert_eq!(
            search_url(base, 1, "love", &[]),
            "https://dilib.vn/search.php?page=1&find=love&media=5"
        );
        let main = [FilterChange {
            position: 0,
            select_state: Some(4),
            ..FilterChange::default()
        }];
        assert_eq!(
            search_url(base, 1, "", &main),
            "https://dilib.vn/search.php?page=1&chinh=action&media=5"
        );
        let sort = [FilterChange {
            position: 2,
            select_state: Some(4),
            ..FilterChange::default()
        }];
        assert_eq!(
            search_url(base, 2, "", &sort),
            "https://dilib.vn/search.php?page=2&media=5&sort=5"
        );
    }

    #[test]
    fn custom_urls_keep_scheme_and_host() {
        assert_eq!(
            sanitize_custom_url("", BASE_URL).as_deref(),
            Some("https://dilib.vn")
        );
        assert_eq!(
            sanitize_custom_url("https://dilib.vn/some/path?x=1", BASE_URL).as_deref(),
            Some("https://dilib.vn")
        );
        assert_eq!(
            sanitize_custom_url("http://dilib.vn:8080/", BASE_URL).as_deref(),
            Some("http://dilib.vn:8080")
        );
        assert_eq!(sanitize_custom_url("nonsense", BASE_URL), None);
    }

    #[test]
    fn image_urls_without_a_host_get_https() {
        assert_eq!(
            normalize_image_url("//cdn.test/a.webp"),
            "https://cdn.test/a.webp"
        );
        assert_eq!(
            normalize_image_url("https://cdn.test/a.webp"),
            "https://cdn.test/a.webp"
        );
    }
}
