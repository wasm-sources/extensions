#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ego_tree::NodeRef;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://www.zettruyen6.com";
const SOURCE_ID: i64 = 893_747_327_087_652_119;
const BASE_URL_PREF: &str = "overrideBaseUrl";
const HOST_OFFSET_SECS: i32 = 7 * 3600;
const PER_PAGE: i32 = 100;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_UNKNOWN: i32 = 0;

const SORT_VALUES: &[&str] = &["latest", "rating", "bookmark", "name_asc", "name_desc"];
const STATUS_VALUES: &[&str] = &["all", "Đang", "Hoàn thành"];
const TYPE_VALUES: &[&str] = &["all", "manga", "manhua", "manhwa"];
const CHAPTER_VALUES: &[&str] = &["all", "1-100", "101-500", "501-1000", "1001-plus"];

const GENRES: &[(&str, &str)] = &[
    ("Action", "action"),
    ("Adventure", "adventure"),
    ("Anime", "anime"),
    ("Chuyển Sinh", "chuyen-sinh"),
    ("Cổ Đại", "co-dai"),
    ("Comedy", "comedy"),
    ("Comic", "comic"),
    ("Cooking", "cooking"),
    ("Doujinshi", "doujinshi"),
    ("Drama", "drama"),
    ("Fantasy", "fantasy"),
    ("Gender Bender", "gender-bender"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Live action", "live-action"),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
    ("Manhwa", "manhwa"),
    ("Martial Arts", "martial-arts"),
    ("Mecha", "mecha"),
    ("Mystery", "mystery"),
    ("Ngôn Tình", "ngon-tinh"),
    ("Psychological", "psychological"),
    ("Romance", "romance"),
    ("School Life", "school-life"),
    ("Sci-fi", "sci-fi"),
    ("Shoujo", "shoujo"),
    ("Shoujo Ai", "shoujo-ai"),
    ("Shounen", "shounen"),
    ("Shounen Ai", "shounen-ai"),
    ("Slice of Life", "slice-of-life"),
    ("Sports", "sports"),
    ("Supernatural", "supernatural"),
    ("Thiếu Nhi", "thieu-nhi"),
    ("Tragedy", "tragedy"),
    ("Trinh Thám", "trinh-tham"),
    ("Truyện Màu", "truyen-mau"),
    ("Truyện scan", "truyen-scan"),
    ("Tu Tiên", "tu-tien"),
    ("Webtoon", "webtoon"),
    ("Xuyên Không", "xuyen-khong"),
    ("Đam Mỹ", "dam-my"),
];

const BLOCK_ELEMENTS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "dd",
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
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];

#[derive(Deserialize, Default)]
#[serde(default)]
struct ChapterListResponse {
    success: bool,
    data: Option<ChapterData>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ChapterData {
    chapters: Vec<ChapterDto>,
    last_page: i32,
    current_page: i32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ChapterDto {
    chapter_num: Option<f64>,
    view: Option<i64>,
    chapter_name: String,
    chapter_slug: String,
    updated_at: Option<String>,
}

pub struct ZetTruyen {
    info: SourceInfo,
    net: Net,
    base_url: Mutex<String>,
}

impl ZetTruyen {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ZetTruyen".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("ZetTruyen ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            net,
            base_url: Mutex::new(DEFAULT_BASE_URL.to_owned()),
        }
    }

    fn base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| DEFAULT_BASE_URL.to_owned(), |guard| guard.clone())
    }

    fn build_preferences(current: String) -> Vec<Preference> {
        vec![Preference::EditTextPreference {
            key: Some(BASE_URL_PREF.to_owned()),
            title: Some("Tên miền tự chọn".to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some("Tên miền tự chọn".to_owned()),
            dialog_message: Some("Bỏ trống để sử dụng giá trị mặc định".to_owned()),
            text: None,
        }]
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn chapter_page(
        &self,
        slug: &str,
        page: i32,
    ) -> Result<ChapterListResponse, SourceError> {
        let mut url = Url::parse(&format!("{}/api/comics/{slug}/chapters", self.base_url()))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("per_page", &PER_PAGE.to_string())
            .append_pair("order", "desc");
        let request = Request::get(url.as_str()).header("Accept", "application/json");
        let response = self.net.send(request).await?.success()?;
        let body = response.text();
        serde_json::from_str(&body)
            .map_err(|error| SourceError::Other(format!("parse chapter list: {error}")))
    }

    async fn browse(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = browse_url(&self.base_url(), page, query, changes)?;
        let (doc, base) = self.get_doc(&url).await?;
        parse_manga_page(&doc, &base)
    }
}

fn browse_url(
    base_url: &str,
    page: i32,
    query: &str,
    changes: &[FilterChange],
) -> Result<String, SourceError> {
    let mut url = Url::parse(&format!("{base_url}/tim-kiem-nang-cao"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let mut pairs: Vec<(String, String)> = Vec::new();
    if !query.trim().is_empty() {
        pairs.push(("name".to_owned(), query.to_owned()));
    }
    pairs.push(("page".to_owned(), page.to_string()));
    pairs.push((
        "sort".to_owned(),
        value_at(SORT_VALUES, select_state(changes, 0), "latest"),
    ));
    pairs.push((
        "status".to_owned(),
        value_at(STATUS_VALUES, select_state(changes, 1), "all"),
    ));
    pairs.push((
        "type".to_owned(),
        value_at(TYPE_VALUES, select_state(changes, 2), "all"),
    ));
    pairs.push((
        "chapterRange".to_owned(),
        value_at(CHAPTER_VALUES, select_state(changes, 3), "all"),
    ));
    pairs.push(("genres".to_owned(), selected_genres(changes)));
    let mut query_pairs = url.query_pairs_mut();
    for (key, value) in pairs {
        query_pairs.append_pair(&key, &value);
    }
    drop(query_pairs);
    Ok(url.to_string())
}

fn browse_url_only_sort(
    base_url: &str,
    page: i32,
    sort_index: usize,
) -> Result<String, SourceError> {
    let mut url = Url::parse(&format!("{base_url}/tim-kiem-nang-cao"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    url.query_pairs_mut()
        .append_pair("page", &page.to_string())
        .append_pair("sort", &value_at(SORT_VALUES, sort_index, "latest"));
    Ok(url.to_string())
}

fn value_at(values: &[&str], index: usize, default: &str) -> String {
    values
        .get(index)
        .map_or_else(|| default.to_owned(), |value| (*value).to_owned())
}

fn select_state(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0)
}

fn selected_genres(changes: &[FilterChange]) -> String {
    let mut checked = vec![false; GENRES.len()];
    for change in changes.iter().filter(|change| change.position == 4) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(state) = inner.check_box_state
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = checked.get_mut(index)
        {
            *slot = state;
        }
    }
    GENRES
        .iter()
        .zip(&checked)
        .filter_map(|((_, id), &state)| state.then_some(*id))
        .collect::<Vec<_>>()
        .join(",")
}

fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Sắp xếp".to_owned(),
            values: vec![
                "Mới cập nhật".to_owned(),
                "Xếp hạng".to_owned(),
                "Số lượng bookmark".to_owned(),
                "Tên A-Z".to_owned(),
                "Tên Z-A".to_owned(),
            ],
            default: 0,
        },
        Filter::Select {
            name: "Trạng thái".to_owned(),
            values: vec![
                "Tất cả".to_owned(),
                "Đang tiến hành".to_owned(),
                "Hoàn thành".to_owned(),
            ],
            default: 0,
        },
        Filter::Select {
            name: "Loại truyện".to_owned(),
            values: vec![
                "Tất cả".to_owned(),
                "Manga".to_owned(),
                "Manhua".to_owned(),
                "Manhwa".to_owned(),
            ],
            default: 0,
        },
        Filter::Select {
            name: "Số chương".to_owned(),
            values: vec![
                "Tất cả".to_owned(),
                "1 - 100 chương".to_owned(),
                "101 - 500 chương".to_owned(),
                "501 - 1000 chương".to_owned(),
                "Trên 1000 chương".to_owned(),
            ],
            default: 0,
        },
        Filter::Group {
            name: "Thể loại".to_owned(),
            filters: GENRES
                .iter()
                .map(|(name, _)| Filter::CheckBox {
                    name: (*name).to_owned(),
                    default: false,
                })
                .collect(),
        },
    ]
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    for child in element.children() {
        append_text(&mut out, child);
    }
    normalize_ws(&out)
}

fn append_text(out: &mut String, node: NodeRef<'_, Node>) {
    if let Node::Text(text) = node.value() {
        out.push_str(&text.text);
        return;
    }
    let Some(element) = ElementRef::wrap(node) else {
        return;
    };
    let block = BLOCK_ELEMENTS.contains(&element.value().name()) || element.value().name() == "br";
    if block {
        out.push(' ');
    }
    for child in element.children() {
        append_text(out, child);
    }
    if block {
        out.push(' ');
    }
}

fn normalize_ws(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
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
    normalize_ws(&raw)
}

fn whole_text(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    for child in element.children() {
        append_whole(&mut out, child);
    }
    out.trim().to_owned()
}

fn append_whole(out: &mut String, node: NodeRef<'_, Node>) {
    if let Node::Text(text) = node.value() {
        out.push_str(&text.text);
        return;
    }
    let Some(element) = ElementRef::wrap(node) else {
        return;
    };
    if element.value().name() == "br" {
        out.push('\n');
        return;
    }
    for child in element.children() {
        append_whole(out, child);
    }
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_origin(url: &str) -> String {
    Url::parse(url).map_or_else(|_| url.to_owned(), |parsed| parsed.path().to_owned())
}

fn parse_manga_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = selector("div.grid a[href*=\"truyen-tranh\"]")?;
    let title_sel = selector("span.line-clamp-2")?;
    let img_sel = selector("img")?;
    let mut mangas = Vec::new();
    for element in doc.select(&item_sel) {
        let Some(title) = element.select(&title_sel).next().map(jsoup_text) else {
            return Err(SourceError::Other("missing manga title".to_owned()));
        };
        mangas.push(SManga {
            url: strip_origin(&abs_url(base, element, "href")),
            title: Some(title),
            thumbnail_url: element
                .select(&img_sel)
                .next()
                .map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        has_next_page: !mangas.is_empty(),
        mangas,
    })
}

fn next_element_sibling(element: ElementRef<'_>) -> Option<ElementRef<'_>> {
    element.next_siblings().find_map(ElementRef::wrap)
}

fn info_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let candidates = selector("div, span, p")?;
    Ok(doc
        .select(&candidates)
        .find(|element| own_text(*element) == label)
        .and_then(next_element_sibling)
        .map(jsoup_text))
}

fn inside_header(element: ElementRef<'_>) -> bool {
    element
        .ancestors()
        .filter_map(ElementRef::wrap)
        .any(|ancestor| ancestor.value().name() == "header")
}

fn genres_value(doc: &Html) -> Result<Option<Vec<String>>, SourceError> {
    let label_sel = selector("div, span")?;
    let anchor_sel = selector("a")?;
    let Some(label) = doc
        .select(&label_sel)
        .find(|element| own_text(*element) == "Thể loại" && !inside_header(*element))
    else {
        return Ok(None);
    };
    Ok(next_element_sibling(label)
        .map(|sibling| sibling.select(&anchor_sel).map(jsoup_text).collect()))
}

fn parse_status(status: Option<&str>) -> i32 {
    let Some(status) = status else {
        return STATUS_UNKNOWN;
    };
    let lowered = status.to_lowercase();
    if lowered.contains(&"Đang tiến hành".to_lowercase()) {
        STATUS_ONGOING
    } else if lowered.contains(&"Hoàn Thành".to_lowercase()) {
        STATUS_COMPLETED
    } else {
        STATUS_UNKNOWN
    }
}

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = text.get(start..)?;
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && c != '.' && c != ',')
        .unwrap_or(raw.len());
    let number = raw.get(..end)?;
    let suffix = raw
        .get(end..)?
        .trim_start()
        .split(|c: char| !c.is_alphanumeric())
        .next()?;
    let multiplier = match suffix.to_ascii_uppercase().as_str() {
        "K" => 1e3,
        "M" => 1e6,
        "B" => 1e9,
        _ => return number.replace([',', '.'], "").parse().ok(),
    };
    let value = (number.replace(',', ".").parse::<f64>().ok()? * multiplier).round();
    value.to_string().parse().ok()
}
fn rating(doc: &Html) -> Result<Option<ext_common::api::MangaRating>, SourceError> {
    let votes = doc
        .select(&selector("script[type='application/ld+json']")?)
        .find_map(|s| {
            let html = s.inner_html();
            let raw = html
                .split_once("\"ratingCount\"")?
                .1
                .trim_start()
                .strip_prefix(':')?
                .trim_start();
            raw.split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok()
        });
    Ok(doc
        .select(&selector("p.text-rating")?)
        .next()
        .map(jsoup_text)
        .and_then(|s| s.split('/').next()?.trim().parse().ok())
        .and_then(|v| ext_common::metadata::rating_from_scale(v, 5.0, votes)))
}
fn age_rating(age: &str) -> Option<ext_common::api::ContentRating> {
    use ext_common::api::ContentRating;
    let number = age
        .split_once('+')?
        .0
        .rsplit(|c: char| !c.is_ascii_digit())
        .next()?
        .parse::<u32>()
        .ok()?;
    Some(match number {
        18.. => ContentRating::Adults,
        16.. => ContentRating::Mature,
        13.. => ContentRating::Teen,
        _ => ContentRating::Everyone,
    })
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_sel = selector("h1")?;
    let thumb_sel = selector("img[src*=\"/thumb/\"]")?;
    let description_sel = selector("p.comic-content")?;
    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let mut seen = std::collections::HashSet::new();
    let genres = genres_value(doc)?.unwrap_or_default();
    let mut extra_info = Vec::new();
    for label in [
        "Loại",
        "Nhóm dịch",
        "Tổng số chap",
        "Ngày tạo",
        "Cập nhật",
        "Độ tuổi",
    ] {
        if let Some(value) = info_value(doc, label)? {
            extra_info.push(ext_common::api::ExtraInfo {
                label: label.into(),
                value,
            });
        }
    }
    let alt_titles = info_value(doc, "Tên khác")?
        .iter()
        .flat_map(|s| s.split(','))
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.to_lowercase() != "đang cập nhật"
                && *s != title
                && seen.insert((*s).to_owned())
        })
        .map(str::to_owned)
        .collect();
    Ok(SManga {
        title: Some(title),
        thumbnail_url: doc
            .select(&thumb_sel)
            .next()
            .map(|img| abs_url(base, img, "src")),
        author: info_value(doc, "Tác giả")?.filter(|s| s.to_lowercase() != "đang cập nhật"),
        status: parse_status(info_value(doc, "Trạng thái")?.as_deref()),

        alt_titles,
        extra_info,
        original_language: genres
            .iter()
            .find_map(|s| ext_common::metadata::comic_type_language(s))
            .or(info_value(doc, "Loại")?
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language))
            .map(str::to_owned),
        genres,
        content_rating: info_value(doc, "Độ tuổi")?.as_deref().and_then(age_rating),
        rating: rating(doc)?,
        stats: ext_common::api::MangaStats {
            views: info_value(doc, "Lượt xem")?
                .as_deref()
                .and_then(parse_count),
            followers: doc
                .select(&selector("p")?)
                .map(jsoup_text)
                .find(|s| s.starts_with("Đã theo dõi bởi"))
                .as_deref()
                .and_then(parse_count),
            likes: None,
        },
        description: doc
            .select(&description_sel)
            .next()
            .map(whole_text)
            .map(|text| {
                text.lines()
                    .map(str::trim_start)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .filter(|text| !text.is_empty()),
        ..SManga::default()
    })
}

fn parse_chapter_list(data: &ChapterData, slug: &str) -> Vec<SChapter> {
    data.chapters
        .iter()
        .map(|chapter| SChapter {
            url: format!(
                "/truyen-tranh/{slug}/{}",
                chapter.chapter_slug.replace("chapter-", "chuong-")
            ),
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "The legacy chapter number uses f32 alongside the full precision string"
            )]
            chapter_number: chapter.chapter_num.map_or(-1.0, |n| n as f32),
            number: chapter
                .chapter_num
                .map(ext_common::metadata::chapter_number_string),
            stats: ext_common::api::ChapterStats {
                views: chapter.view,
                likes: None,
            },
            name: chapter.chapter_name.clone(),
            date_upload: chapter
                .updated_at
                .as_deref()
                .map(|raw| raw.split('.').next().unwrap_or_default())
                .map_or(0, parse_date),
            ..SChapter::default()
        })
        .collect()
}

fn parse_date(raw: &str) -> i64 {
    let Ok(naive) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S") else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(HOST_OFFSET_SECS) else {
        return 0;
    };
    zone.from_local_datetime(&naive)
        .single()
        .map_or(0, |instant| instant.timestamp_millis())
}

fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let primary = selector("div.center img")?;
    let fallback = selector("div.w-full.mx-auto.center img")?;
    let mut images: Vec<String> = doc
        .select(&primary)
        .map(|img| abs_url(base, img, "src"))
        .collect();
    if images.is_empty() {
        images = doc
            .select(&fallback)
            .map(|img| abs_url(base, img, "src"))
            .collect();
    }
    Ok(images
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

#[async_trait]
impl Source for ZetTruyen {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Self::build_preferences(self.base_url()))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
        {
            let next = if text.trim().is_empty() {
                Some(DEFAULT_BASE_URL.to_owned())
            } else {
                http_url(&text).map(|parsed| parsed.origin().ascii_serialization())
            };
            if let Some(next) = next
                && let Ok(mut guard) = self.base_url.lock()
            {
                *guard = next;
            }
        }
        Ok(Self::build_preferences(self.base_url()))
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = browse_url_only_sort(&self.base_url(), page, 1)?;
        let (doc, base) = self.get_doc(&url).await?;
        parse_manga_page(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = browse_url_only_sort(&self.base_url(), page, 0)?;
        let (doc, base) = self.get_doc(&url).await?;
        parse_manga_page(&doc, &base)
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
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.rsplit('/').next().unwrap_or_default().to_owned();
        let details = {
            let (doc, base) = self
                .get_doc(&format!("{}{}", self.base_url(), manga.url))
                .await?;
            let mut parsed = parse_details(&doc, &base)?;
            parsed.url.clone_from(&manga.url);
            parsed.initialized = true;
            parsed
        };
        let fetched_chapters = if fetch_chapters {
            let mut fetched = self.fetch_all_chapters(&slug).await?;
            if let Some(team) = std::iter::once(&details)
                .chain(std::iter::once(&manga))
                .flat_map(|m| &m.extra_info)
                .find(|i| i.label == "Nhóm dịch")
            {
                for chapter in &mut fetched {
                    chapter.scanlators = vec![team.value.clone()];
                }
            }
            Some(fetched)
        } else {
            None
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: fetched_chapters.unwrap_or(chapters),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base_url();
        let manga_url = manga.map(|manga| format!("{base}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{}{}", self.base_url(), chapter.url))
            .await?;
        parse_pages(&doc, &base)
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

impl ZetTruyen {
    async fn fetch_all_chapters(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let first = self.chapter_page(slug, 1).await?;
        let Some(data) = first.data else {
            return Ok(Vec::new());
        };
        let mut chapters = parse_chapter_list(&data, slug);
        for page in 2..=data.last_page.max(1) {
            let response = self.chapter_page(slug, page).await?;
            if let Some(page_data) = response.data {
                chapters.extend(parse_chapter_list(&page_data, slug));
            }
        }
        Ok(chapters)
    }
}

fn http_url(value: &str) -> Option<Url> {
    let url = Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_dates_are_read_in_vietnam_time() {
        assert_eq!(parse_date("2026-06-04T13:17:09"), 1_780_553_829_000);
        assert_eq!(parse_date("2026-06-04T13:16:41"), 1_780_553_801_000);
        assert_eq!(parse_date("nope"), 0);
    }

    #[test]
    fn browse_urls_follow_the_filter_order() {
        let url = browse_url("https://example.org", 2, "love", &[]).unwrap();
        assert_eq!(
            url,
            "https://example.org/tim-kiem-nang-cao?name=love&page=2&sort=latest&status=all&type=all&chapterRange=all&genres="
        );
        let sorted = browse_url_only_sort("https://example.org", 1, 3).unwrap();
        assert_eq!(
            sorted,
            "https://example.org/tim-kiem-nang-cao?page=1&sort=name_asc"
        );
    }

    #[test]
    fn checked_genres_are_joined_with_commas() {
        let changes = vec![FilterChange {
            position: 4,
            group_change: Some(Box::new(FilterChange {
                position: 2,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }];
        assert_eq!(selected_genres(&changes), "anime");
        assert_eq!(selected_genres(&[]), "");
    }

    #[test]
    fn chapter_slugs_lose_the_chapter_prefix() {
        let data = ChapterData {
            chapters: vec![ChapterDto {
                chapter_num: Some(322.0),
                view: Some(17),
                chapter_name: "Chapter 322".to_owned(),
                chapter_slug: "chapter-322".to_owned(),
                updated_at: Some("2026-06-04T13:17:09.000000Z".to_owned()),
            }],
            last_page: 4,
            current_page: 1,
        };
        let chapters = parse_chapter_list(&data, "slug");
        assert_eq!(
            chapters.first().unwrap().url,
            "/truyen-tranh/slug/chuong-322"
        );
        assert_eq!(chapters.first().unwrap().date_upload, 1_780_553_829_000);
    }

    #[test]
    fn whole_text_keeps_inner_whitespace_and_own_text_does_not() {
        let html = Html::parse_fragment(
            "<p class=\"comic-content\"><b>A</b> is\n        <b>B</b> and C</p>",
        );
        let paragraph = html
            .select(&selector("p.comic-content").unwrap())
            .next()
            .unwrap();
        assert_eq!(whole_text(paragraph), "A is\n        B and C");
        let label = Html::parse_fragment("<div> <span>x</span> Label </div>");
        let div = label.select(&selector("div").unwrap()).next().unwrap();
        assert_eq!(own_text(div), "Label");
    }
}
