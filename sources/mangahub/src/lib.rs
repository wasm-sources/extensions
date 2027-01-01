#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ego_tree::NodeRef;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://mangahub.ru";
const SOURCE_ID: i64 = 8_601_336_865_408_732_240;
const BASE_URL_PREF: &str = "overrideBaseUrl";
const FILTER_HINT: &str = "Нажмите «Сбросить», чтобы загрузить фильтры";
const HOST_OFFSET_SECS: i32 = 7 * 3600;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 3;
const STATUS_PUBLISHING_FINISHED: i32 = 5;
const STATUS_UNKNOWN: i32 = 0;

const BLOCK_ELEMENTS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "br",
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

static CHAPTER_NUMBER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"Глава\s*([\d.]+)").ok());

pub struct Mangahub {
    info: SourceInfo,
    net: Net,
    base_url: Mutex<String>,
}

impl Mangahub {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Mangahub".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Mangahub ({})", lang.to_uppercase()),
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
            title: Some("Домен".to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some("Домен".to_owned()),
            dialog_message: Some(
                "Оставьте пустым, чтобы использовать домен по умолчанию".to_owned(),
            ),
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

    async fn catalog(
        &self,
        sort: &str,
        page: i32,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = catalog_url(&self.base_url(), sort, page, changes)?;
        let (doc, base) = self.get_doc(&url).await?;
        parse_catalog(&doc, &base)
    }
}

fn catalog_url(
    base_url: &str,
    sort: &str,
    page: i32,
    changes: &[FilterChange],
) -> Result<String, SourceError> {
    let mut url = Url::parse(base_url).map_err(|error| SourceError::Other(error.to_string()))?;
    push_path(&mut url, "explore");
    let segments = [
        range_segment(changes, 2, "year", false),
        range_segment(changes, 1, "items", false),
        range_segment(changes, 0, "rating", true),
    ];
    for segment in segments.into_iter().flatten() {
        push_path(&mut url, &segment);
    }
    push_path(&mut url, &format!("sort-is-{sort}"));
    if page > 1 {
        url.query_pairs_mut().append_pair("page", &page.to_string());
    }
    Ok(url.to_string())
}

fn push_path(url: &mut Url, segment: &str) {
    let path = format!("{}/{}", url.path().trim_end_matches('/'), segment);
    url.set_path(&path);
}

fn range_values(changes: &[FilterChange], position: i32) -> (String, String) {
    let mut min = String::new();
    let mut max = String::new();
    for change in changes.iter().filter(|change| change.position == position) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(text) = inner.text_state.as_ref()
        {
            match inner.position {
                0 => min.clone_from(text),
                1 => max.clone_from(text),
                _ => {}
            }
        }
    }
    (min, max)
}

fn range_segment(
    changes: &[FilterChange],
    position: i32,
    prefix: &str,
    rating: bool,
) -> Option<String> {
    let (min, max) = range_values(changes, position);
    let min = if rating {
        rating_value(&min)
    } else {
        int_value(&min)
    };
    let max = if rating {
        rating_value(&max)
    } else {
        int_value(&max)
    };
    match (min, max) {
        (Some(min), Some(max)) => Some(format!("{prefix}-from-{min}-to-{max}")),
        (Some(min), None) => Some(format!("{prefix}-from-{min}")),
        (None, Some(max)) => Some(format!("{prefix}-to-{max}")),
        (None, None) => None,
    }
}

fn rating_value(raw: &str) -> Option<String> {
    let value: f32 = raw.parse().ok()?;
    let clamped = value.clamp(0.0, 10.0);
    Some(format!("{clamped:.1}"))
}

fn int_value(raw: &str) -> Option<String> {
    let value: i64 = raw.parse().ok()?;
    (value > 0).then(|| value.to_string())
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
    let block = BLOCK_ELEMENTS.contains(&element.value().name());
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

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_origin(url: &str) -> String {
    Url::parse(url).map_or_else(
        |_| url.to_owned(),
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

fn parse_catalog(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = selector("div.item-grid")?;
    let link_sel = selector("a.fw-medium")?;
    let img_sel = selector("img.item-grid-image")?;
    let mut mangas = Vec::new();
    for element in doc.select(&item_sel) {
        let link = element
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing title link".to_owned()))?;
        mangas.push(SManga {
            url: strip_origin(&abs_url(base, link, "href")),
            title: Some(jsoup_text(link)),
            thumbnail_url: element
                .select(&img_sel)
                .next()
                .map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc
            .select(&selector(".pagination .page-item:last-child a")?)
            .next()
            .is_some(),
    })
}

fn attr_name_contains(element: ElementRef<'_>, needle: &str) -> bool {
    element
        .value()
        .has_class("attr-name", scraper::CaseSensitivity::CaseSensitive)
        && jsoup_text(element)
            .to_lowercase()
            .contains(&needle.to_lowercase())
}

fn attr_value_after(doc: &Html, needle: &str) -> Result<Option<String>, SourceError> {
    let name_sel = selector(".attr-name")?;
    Ok(doc
        .select(&name_sel)
        .find(|element| attr_name_contains(*element, needle))
        .and_then(|element| element.next_siblings().find_map(ElementRef::wrap))
        .filter(|sibling| {
            sibling
                .value()
                .has_class("attr-value", scraper::CaseSensitivity::CaseSensitive)
        })
        .map(jsoup_text))
}

fn attr_values(doc: &Html, names: &[&str]) -> Result<Option<String>, SourceError> {
    let name_sel = selector(".attr-name")?;
    let link_sel = selector("a")?;
    let mut values: Vec<String> = Vec::new();
    for name in names {
        for element in doc
            .select(&name_sel)
            .filter(|element| attr_name_contains(*element, name))
        {
            let Some(value) =
                element
                    .next_siblings()
                    .find_map(ElementRef::wrap)
                    .filter(|sibling| {
                        sibling
                            .value()
                            .has_class("attr-value", scraper::CaseSensitivity::CaseSensitive)
                    })
            else {
                continue;
            };
            for link in value.select(&link_sel) {
                let text = jsoup_text(link);
                let text = text.trim_end_matches(',').to_owned();
                if !text.is_empty() && !values.contains(&text) {
                    values.push(text);
                }
            }
        }
    }
    if values.is_empty() {
        Ok(None)
    } else {
        Ok(Some(values.join(", ")))
    }
}

fn parse_details(doc: &Html, base: &Url, manga_url: &str) -> Result<SManga, SourceError> {
    let title_sel = selector(".detail-panel h1")?;
    let tags_sel = selector(".tags a")?;
    let description_sel = selector(".markdown-style.text-expandable-content")?;
    let thumbnail_sel = selector("img.cover-detail")?;

    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let genre = doc
        .select(&tags_sel)
        .map(|tag| jsoup_text(tag).trim_start_matches('#').to_owned())
        .collect::<Vec<_>>()
        .join(", ");
    let status_element = attr_value_after(doc, "Томов")?;
    let translation = attr_value_after(doc, "Перевод")?;
    let translators = attr_values(doc, &["Переводчик"])?;
    let mut memo = Map::new();
    if let Some(translators) = translators
        .as_ref()
        .filter(|value| !value.trim().is_empty())
    {
        memo.insert("translators".to_owned(), Value::String(translators.clone()));
    }
    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(title),
        author: attr_values(doc, &["Автор", "Сценарист"])?,
        artist: attr_values(doc, &["Художник"])?,
        genre: Some(genre),
        description: doc
            .select(&description_sel)
            .next()
            .map(jsoup_text)
            .filter(|text| !text.is_empty()),
        status: parse_status(status_element.as_deref(), translation.as_deref()),
        thumbnail_url: doc
            .select(&thumbnail_sel)
            .next()
            .map(|img| abs_url(base, img, "src")),
        memo,
        ..SManga::default()
    })
}

fn parse_status(status: Option<&str>, translation: Option<&str>) -> i32 {
    let Some(status) = status else {
        return STATUS_UNKNOWN;
    };
    if status.contains("продолжается") {
        STATUS_ONGOING
    } else if status.contains("приостановлен") {
        STATUS_ON_HIATUS
    } else if status.contains("завершен") || status.contains("выпуск прекращён")
    {
        if translation.is_some_and(|value| value.contains("Завершен")) {
            STATUS_COMPLETED
        } else {
            STATUS_PUBLISHING_FINISHED
        }
    } else {
        STATUS_UNKNOWN
    }
}

fn chapter_number(name: &str) -> f32 {
    CHAPTER_NUMBER_RE
        .as_ref()
        .and_then(|re| re.captures(name))
        .and_then(|captures| captures.get(1))
        .and_then(|matched| matched.as_str().parse::<f32>().ok())
        .unwrap_or(-1.0)
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(raw.trim(), "%d.%m.%Y") else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(HOST_OFFSET_SECS) else {
        return 0;
    };
    zone.from_local_datetime(&naive)
        .single()
        .map_or(0, |instant| instant.timestamp_millis())
}

fn parse_chapters(
    doc: &Html,
    base: &Url,
    translators: Option<&str>,
) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = selector(".detail-items .detail-item")?;
    let link_sel = selector("div.align-items-center > a")?;
    let date_sel = selector("div.text-muted")?;
    let mut chapters = Vec::new();
    for element in doc.select(&item_sel) {
        let link = element
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let name = jsoup_text(link);
        chapters.push(SChapter {
            name: name.clone(),
            date_upload: parse_date(element.select(&date_sel).next().map(jsoup_text).as_deref()),
            url: strip_origin(&abs_url(base, link, "href")),
            chapter_number: chapter_number(&name),
            scanlator: translators
                .filter(|value| !value.trim().is_empty())
                .map(str::to_owned),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn parse_pages(doc: &Html) -> Result<Vec<Page>, SourceError> {
    let image_sel = selector("img.reader-viewer-img")?;
    Ok(doc
        .select(&image_sel)
        .enumerate()
        .map(|(index, image)| {
            let raw = image.attr("data-src").unwrap_or_default();
            let url = if raw.starts_with("//") {
                format!("https:{raw}")
            } else {
                raw.to_owned()
            };
            Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            }
        })
        .collect())
}

fn filter_list() -> Vec<Filter> {
    vec![
        range_filter("Рейтинг"),
        range_filter("Количество глав"),
        range_filter("Год выпуска"),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_HINT.to_owned(),
        },
    ]
}

fn range_filter(name: &str) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: vec![
            Filter::Text {
                name: "От".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "До".to_owned(),
                default: String::new(),
            },
        ],
    }
}

fn http_url(value: &str) -> Option<Url> {
    let url = Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for Mangahub {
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
        self.catalog("rating", page, &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalog("update", page, &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            return self.catalog("rating", page, filters).await;
        }
        let mut url =
            Url::parse(&self.base_url()).map_err(|error| SourceError::Other(error.to_string()))?;
        push_path(&mut url, "search");
        push_path(&mut url, "title");
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("query", query);
            if page > 1 {
                pairs.append_pair("page", &page.to_string());
            }
        }
        let (doc, base) = self.get_doc(url.as_str()).await?;
        parse_catalog(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let base = self.base_url();
        let details = if fetch_details {
            let (doc, base_url) = self.get_doc(&format!("{base}{}", manga.url)).await?;
            let mut parsed = parse_details(&doc, &base_url, &manga.url)?;
            parsed.initialized = true;
            Some(parsed)
        } else {
            None
        };
        let fetched = if fetch_chapters {
            let (doc, base_url) = self
                .get_doc(&format!("{base}{}/chapters", manga.url))
                .await?;
            let translators = manga.memo.get("translators").and_then(Value::as_str);
            Some(parse_chapters(&doc, &base_url, translators)?)
        } else {
            None
        };
        Ok(MangaUpdate {
            manga: details.unwrap_or(manga),
            chapters: fetched.unwrap_or(chapters),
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
        let (doc, _base) = self
            .get_doc(&format!("{}{}", self.base_url(), chapter.url))
            .await?;
        parse_pages(&doc)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_dates_use_the_recorder_timezone() {
        assert_eq!(parse_date(Some("04.01.2021")), 1_609_693_200_000);
        assert_eq!(parse_date(Some("nope")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn chapter_numbers_come_from_the_name() {
        assert_eq!(chapter_number("Том 1. Глава 158 - Эпилог"), 158.0);
        assert_eq!(chapter_number("Глава 12.5"), 12.5);
        assert_eq!(chapter_number("Вне главы"), -1.0);
    }

    #[test]
    fn status_prefers_the_translation_being_finished() {
        assert_eq!(
            parse_status(Some("1, выпуск завершен"), Some("Завершен")),
            2
        );
        assert_eq!(
            parse_status(Some("1, выпуск завершен"), Some("Продолжается")),
            5
        );
        assert_eq!(parse_status(Some("выпуск продолжается"), None), 1);
        assert_eq!(parse_status(Some("выпуск приостановлен"), None), 3);
        assert_eq!(parse_status(Some("?"), None), 0);
        assert_eq!(parse_status(None, None), 0);
    }

    #[test]
    fn catalog_urls_keep_the_explore_shape() {
        assert_eq!(
            catalog_url("https://mangahub.ru", "rating", 1, &[]).unwrap(),
            "https://mangahub.ru/explore/sort-is-rating"
        );
        assert_eq!(
            catalog_url("https://mangahub.ru", "update", 2, &[]).unwrap(),
            "https://mangahub.ru/explore/sort-is-update?page=2"
        );
    }

    #[test]
    fn range_segments_fold_into_the_path() {
        let changes = [FilterChange {
            position: 0,
            group_change: Some(Box::new(FilterChange {
                position: 0,
                text_state: Some("7.554".to_owned()),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }];
        let url = catalog_url("https://mangahub.ru", "rating", 1, &changes).unwrap();
        assert_eq!(
            url,
            "https://mangahub.ru/explore/rating-from-7.6/sort-is-rating"
        );
        assert_eq!(rating_value("11"), Some("10.0".to_owned()));
        assert_eq!(rating_value("-1"), Some("0.0".to_owned()));
        assert_eq!(int_value("0"), None);
        assert_eq!(int_value("12"), Some("12".to_owned()));
    }

    #[test]
    fn pages_upgrade_protocol_relative_urls() {
        let html = Html::parse_fragment(
            "<img class=\"reader-viewer-img\" data-src=\"//1hubst.org/a.jpg\"><img class=\"reader-viewer-img\" data-src=\"https://x/b.jpg\">",
        );
        let pages = parse_pages(&html).unwrap();
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://1hubst.org/a.jpg")
        );
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://x/b.jpg")
        );
    }

    #[test]
    fn details_read_the_attr_pairs() {
        let html = Html::parse_document(
            r#"<div class="detail-panel"><h1>Ты здесь</h1></div>
<div class="attr"><div class="attr-name">Томов</div><div class="attr-value">1, выпуск завершен</div></div>
<div class="attr"><div class="attr-name">Перевод</div><div class="attr-value"><a href="/x">Завершен</a></div></div>
<div class="attr"><div class="attr-name">Автор <span>x</span></div><div class="attr-value"><a href="/p">Д. Цзюнь,</a></div></div>
<div class="d-block tags"><a class="tag" href="/genre/drama">Драма</a><a class="tag" href="/tags/x">#ГГ мужчина</a></div>
<img class="cover cover-detail" src="https://static/x.jpeg">"#,
        );
        let base = Url::parse("https://mangahub.ru").unwrap();
        let manga = parse_details(&html, &base, "/title/youre_here").unwrap();
        assert_eq!(manga.status, 2);
        assert_eq!(manga.author.as_deref(), Some("Д. Цзюнь"));
        assert_eq!(manga.artist, None);
        assert_eq!(manga.genre.as_deref(), Some("Драма, ГГ мужчина"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://static/x.jpeg")
        );
        assert_eq!(manga.url, "/title/youre_here");
    }
}
