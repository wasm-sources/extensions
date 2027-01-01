mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://cuutruyen.moe";
const SOURCE_ID: i64 = 3_973_269_831_131_863_421;
const NAME: &str = "CuuTruyen (unoriginal)";
const PREF_PASSWORD: &str = "website_password";
const DEFAULT_PASSWORD: &str = "5";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const VIETNAM_OFFSET_SECONDS: i32 = 7 * 3600;
const WRONG_PASSWORD_MESSAGE: &str = "Sai mật khẩu truy cập website, hãy kiểm tra trong cài đặt";

static BACKGROUND_IMAGE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"background-image:\s*url\(['"]?(.*?)['"]?\)"#).ok());
static LIVEWIRE_TOKEN_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"livewire_token\s*=\s*'([^']+)'").ok());

const SORTS: &[(&str, &str); 6] = &[
    ("Mới cập nhật", "-updated_at"),
    ("Mới nhất", "-created_at"),
    ("Cũ nhất", "created_at"),
    ("Xem nhiều", "-views"),
    ("A-Z", "name"),
    ("Z-A", "-name"),
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LivewireComponent {
    fingerprint: Map<String, Value>,
    server_memo: Map<String, Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LivewireMessage<'a> {
    fingerprint: &'a Map<String, Value>,
    server_memo: &'a Map<String, Value>,
    updates: Vec<LivewireUpdate>,
}

#[derive(Serialize)]
struct LivewireUpdate {
    #[serde(rename = "type")]
    kind: &'static str,
    payload: Value,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn normalize_text(raw: &str) -> String {
    raw.chars()
        .map(|character| match character {
            '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}' => ' ',
            other => other,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    normalize_text(&element.text().collect::<String>())
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| child.value().as_text().map(|text| text.text.as_ref()))
        .collect();
    normalize_text(&raw)
}

fn resolve_url(base: &Url, raw: &str) -> String {
    let value = raw.trim();
    if value.is_empty() {
        return String::new();
    }
    base.join(value).map_or_default(Into::into)
}

fn abs_attr(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    element
        .attr(attribute)
        .map_or_else(String::new, |raw| resolve_url(base, raw))
}

fn without_domain(url: &str) -> String {
    url.strip_prefix(BASE_URL)
        .map_or_else(|| url.to_owned(), str::to_owned)
}

fn background_image(element: ElementRef<'_>) -> Option<String> {
    let style = element.attr("style")?;
    BACKGROUND_IMAGE_RE
        .as_ref()?
        .captures(style)
        .and_then(|captures| captures.get(1))
        .map(|url| url.as_str().to_owned())
}

fn parse_date(value: Option<&str>) -> i64 {
    let Some(value) = value else {
        return 0;
    };
    let Some(date) = NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S").ok() else {
        return 0;
    };
    FixedOffset::east_opt(VIETNAM_OFFSET_SECONDS)
        .and_then(|zone| zone.from_local_datetime(&date).earliest())
        .map_or(0, |value| value.timestamp_millis())
}

fn document_base(response: &Response) -> Result<Url, SourceError> {
    Url::parse(&response.url)
        .map_err(|error| SourceError::Other(format!("invalid url {}: {error}", response.url)))
}

fn find_password_gate(document: &Html) -> Option<LivewireComponent> {
    let gate_selector = Selector::parse(r#"[wire\:initial-data*="enter-secret"]"#).ok()?;
    let raw = document
        .select(&gate_selector)
        .next()?
        .attr("wire:initial-data")?;
    serde_json::from_str(raw).ok()
}

fn extract_livewire_token(document: &Html) -> Option<String> {
    let script_selector = Selector::parse("script").ok()?;
    let regex = LIVEWIRE_TOKEN_RE.as_ref()?;
    for script in document.select(&script_selector) {
        let data: String = script.text().collect();
        if let Some(token) = regex
            .captures(&data)
            .and_then(|captures| captures.get(1))
            .map(|matched| matched.as_str().to_owned())
        {
            return Some(token);
        }
    }
    None
}

fn info_row<'a>(document: &'a Html, label: &str) -> Option<ElementRef<'a>> {
    let div_selector = Selector::parse("div").ok()?;
    let needle = label.to_lowercase();
    document.select(&div_selector).find(|div| {
        div.children().filter_map(ElementRef::wrap).any(|child| {
            let value = child.value();
            value.name() == "span"
                && value.classes().any(|class| class == "font-semibold")
                && own_text(child).to_lowercase().contains(&needle)
        })
    })
}

fn join_links_text(row: ElementRef<'_>) -> Option<String> {
    let link_selector = Selector::parse("a").ok()?;
    let items: Vec<String> = row.select(&link_selector).map(jsoup_text).collect();
    (!items.is_empty()).then(|| items.join(", "))
}

fn row_plain_span(row: ElementRef<'_>) -> Option<String> {
    row.children()
        .filter_map(ElementRef::wrap)
        .find(|child| {
            let value = child.value();
            value.name() == "span" && !value.classes().any(|class| class == "font-semibold")
        })
        .map(jsoup_text)
}

fn parse_manga_page(document: &Html, base: &Url, page: i32) -> Result<MangasPage, SourceError> {
    let item = selector("div.manga-vertical")?;
    let link = selector("div.p-2 a")?;
    let cover = selector("div.cover")?;
    let mut mangas = Vec::new();
    for element in document.select(&item) {
        let Some(link_element) = element.select(&link).next() else {
            continue;
        };
        mangas.push(SManga {
            url: without_domain(&abs_attr(base, link_element, "href")),
            title: Some(jsoup_text(link_element)),
            thumbnail_url: element.select(&cover).next().and_then(background_image),
            ..SManga::default()
        });
    }
    let next_marker = format!("page={}", page + 1);
    let next = selector(&format!(r#"a[href*="{next_marker}"]"#))?;
    Ok(MangasPage {
        mangas,
        has_next_page: document.select(&next).next().is_some(),
    })
}

fn publication_status(value: &str) -> i32 {
    let s = value.to_lowercase();
    if s.contains("hoàn thành") {
        2
    } else if s.contains("tiến hành") {
        1
    } else if s.contains("tạm ngưng") || s.contains("tạm dừng") {
        6
    } else if s.contains("hủy") || s.contains("huỷ") {
        5
    } else {
        0
    }
}
fn view_count(e: ElementRef<'_>) -> Option<i64> {
    e.attr("abbreviation")
        .and_then(|s| s.parse().ok())
        .or_else(|| parse_count(&jsoup_text(e)))
}
fn alternative_titles(alt_name: Option<&str>, title: &str) -> Vec<String> {
    let mut alt_titles = Vec::new();
    for t in alt_name.unwrap_or_default().split(',').map(str::trim) {
        if !t.is_empty()
            && t.to_lowercase() != title.to_lowercase()
            && !alt_titles.iter().any(|s| s == t)
        {
            alt_titles.push(t.to_owned());
        }
    }
    alt_titles
}

fn parse_details(document: &Html, url: &str) -> Result<SManga, SourceError> {
    let title = document
        .select(&selector("span.grow.text-lg")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("Manga başlığı bulunamadı".to_owned()))?;
    let author = info_row(document, "Tác giả:").and_then(join_links_text);
    let genre = info_row(document, "Thể loại:").and_then(join_links_text);
    let thumbnail_url = document
        .select(&selector("div.cover-frame div.cover, div.cover-frame")?)
        .next()
        .and_then(background_image);
    let mut description = MarkdownDescription::default();
    description.description_element(document.select(&selector("div.mg-plot")?).next(), true);
    let alt_name = info_row(document, "Tên khác:").and_then(row_plain_span);
    description.field("Tên khác", alt_name.as_deref());
    let group = info_row(document, "Nhóm dịch:").and_then(join_links_text);
    description.field("Nhóm dịch", group.as_deref());
    let status_text = info_row(document, "Tình trạng:").and_then(|row| {
        let link_selector = Selector::parse("a").ok()?;
        row.select(&link_selector).next().map(jsoup_text)
    });
    let label = status_text.as_deref().unwrap_or_default().to_lowercase();
    let status = match publication_status(&label) {
        0 if label.contains("dừng") || label.contains("drop") => 7,
        n => n,
    };
    let genres: Vec<_> = genre
        .iter()
        .flat_map(|s| s.split(", "))
        .map(str::to_owned)
        .collect();
    let views = selector(".abbreviation-number")?;
    let code = selector("span.font-bold")?;
    let time = selector("span.timeago[datetime]")?;
    let alt_titles = alternative_titles(alt_name.as_deref(), &title);
    Ok(SManga {
        url: url.to_owned(),
        title: Some(title),
        author,
        genre,
        thumbnail_url,
        alt_titles,
        original_language: genres
            .iter()
            .find_map(|s| ext_common::metadata::comic_type_language(s))
            .map(str::to_owned),
        content_rating: genres
            .iter()
            .any(|g| {
                matches!(
                    g.to_lowercase().as_str(),
                    "nsfw" | "adult" | "18+" | "smut" | "hentai" | "khỏa thân"
                )
            })
            .then_some(ext_common::api::ContentRating::Adults),
        genres,
        stats: ext_common::api::MangaStats {
            views: info_row(document, "Lượt xem:")
                .and_then(|r| r.select(&views).next())
                .and_then(view_count),
            followers: document
                .select(&selector("span")?)
                .map(jsoup_text)
                .find(|t| t.starts_with("Theo dõi ("))
                .and_then(|s| parse_count(&s)),
            likes: None,
        },
        extra_info: [
            ("Nhóm dịch", group),
            (
                "Code",
                info_row(document, "Code:")
                    .and_then(|r| r.select(&code).next())
                    .map(jsoup_text),
            ),
            (
                "Lần cuối",
                info_row(document, "Lần cuối:")
                    .and_then(|r| r.select(&time).next())
                    .and_then(|e| e.attr("datetime"))
                    .map(str::to_owned),
            ),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            Some(ext_common::api::ExtraInfo {
                label: label.to_owned(),
                value: value.filter(|v| !v.is_empty())?,
            })
        })
        .collect(),
        description: description.build(),
        status,
        ..SManga::default()
    })
}

fn parse_chapters(document: &Html) -> Result<Vec<SChapter>, SourceError> {
    let base = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    let item = selector("ul.overflow-y-auto a[href*=\"/truyen/\"]")?;
    let name = selector("div.grow span.text-ellipsis, div.grow span.truncate")?;
    let time = selector("span.timeago[datetime]")?;
    let views = selector(".abbreviation-number")?;
    let links = selector("a")?;
    let scanlators: Vec<_> = info_row(document, "Nhóm dịch:")
        .into_iter()
        .flat_map(|r| r.select(&links))
        .map(jsoup_text)
        .filter(|s| !s.is_empty())
        .collect();
    let mut chapters: Vec<SChapter> = Vec::new();
    for element in document.select(&item) {
        let chapter_name = element.select(&name).next().map_or_default(jsoup_text);
        if chapter_name.is_empty() {
            continue;
        }
        let url = without_domain(&abs_attr(&base, element, "href"));
        if chapters.iter().any(|chapter| chapter.url == url) {
            continue;
        }
        let date = element
            .select(&time)
            .next()
            .and_then(|element| element.attr("datetime"));
        chapters.push(SChapter {
            url,
            scanlators: scanlators.clone(),
            stats: ext_common::api::ChapterStats {
                views: element.select(&views).next().and_then(view_count),
                likes: None,
            },
            name: chapter_name,
            date_upload: parse_date(date),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn listing_url(sort: &str, page: i32) -> Result<String, SourceError> {
    let mut url = Url::parse(&format!("{BASE_URL}/tim-kiem"))
        .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
    url.query_pairs_mut()
        .append_pair("sort", sort)
        .append_pair("filter[status]", "2,1")
        .append_pair("page", &page.to_string());
    Ok(url.into())
}

pub struct Cuutruyenmoe {
    info: SourceInfo,
    net: Net,
    password: Mutex<String>,
}

impl Cuutruyenmoe {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            password: Mutex::new(DEFAULT_PASSWORD.to_owned()),
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    fn current_password(&self) -> String {
        self.password
            .lock()
            .map_or_else(|_| DEFAULT_PASSWORD.to_owned(), |guard| guard.clone())
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn submit_password(
        &self,
        gate: &LivewireComponent,
        csrf_token: String,
        page_url: &str,
    ) -> Result<(), SourceError> {
        let configured = self.current_password();
        let password = if configured.is_empty() {
            DEFAULT_PASSWORD.to_owned()
        } else {
            configured
        };
        let message = LivewireMessage {
            fingerprint: &gate.fingerprint,
            server_memo: &gate.server_memo,
            updates: vec![
                LivewireUpdate {
                    kind: "syncInput",
                    payload: serde_json::json!({
                        "id": "s1",
                        "name": "password",
                        "value": password,
                    }),
                },
                LivewireUpdate {
                    kind: "callMethod",
                    payload: serde_json::json!({
                        "id": "c1",
                        "method": "submit",
                        "params": [],
                    }),
                },
            ],
        };
        let body = serde_json::to_vec(&message)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let request = Request::post(format!("{BASE_URL}/livewire/message/enter-secret"), body)
            .header("Content-Type", "application/json")
            .header("X-CSRF-TOKEN", csrf_token)
            .header("X-Livewire", "true")
            .header("Accept", "text/html, application/xhtml+xml")
            .header("Referer", page_url)
            .header("Origin", BASE_URL);
        self.net.send(request).await?.success()?;
        Ok(())
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let gate_info = {
            let document = Html::parse_document(&response.text());
            find_password_gate(&document).map(|gate| {
                let token = extract_livewire_token(&document);
                (gate, token)
            })
        };
        let Some((gate, token)) = gate_info else {
            return Ok((
                Html::parse_document(&response.text()),
                document_base(&response)?,
            ));
        };
        let csrf_token =
            token.ok_or_else(|| SourceError::Other("Gate: CSRF token not found".to_owned()))?;
        self.submit_password(&gate, csrf_token, url).await?;
        let retry = self.net.send(Request::get(url)).await?.success()?;
        let retry_doc = Html::parse_document(&retry.text());
        if find_password_gate(&retry_doc).is_some() {
            return Err(SourceError::Other(WRONG_PASSWORD_MESSAGE.to_owned()));
        }
        Ok((retry_doc, document_base(&retry)?))
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::EditTextPreference {
            key: Some(PREF_PASSWORD.to_owned()),
            title: Some("Mật khẩu truy cập website".to_owned()),
            summary: Some(format!("Mặc định: {DEFAULT_PASSWORD}")),
            visible: true,
            enabled: true,
            current_value: Some(self.current_password()),
            default: Some(DEFAULT_PASSWORD.to_owned()),
            dialog_title: None,
            dialog_message: None,
            text: None,
        }]
    }
}

#[async_trait]
impl Source for Cuutruyenmoe {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sắp xếp".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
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
            && let Ok(mut guard) = self.password.lock()
        {
            *guard = text;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = listing_url("-views", page)?;
        let (document, base) = self.get_document(&url).await?;
        parse_manga_page(&document, &base, page)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = listing_url("-updated_at", page)?;
        let (document, base) = self.get_document(&url).await?;
        parse_manga_page(&document, &base, page)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort_index = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0);
        let sort = SORTS
            .get(sort_index)
            .map_or(SORTS[0].1, |(_, value)| *value);
        let mut url = Url::parse(&format!("{BASE_URL}/tim-kiem"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("sort", sort);
            if !query.is_empty() {
                pairs.append_pair("keyword", query);
            }
            pairs.append_pair("page", &page.to_string());
        }
        let (document, base) = self.get_document(url.as_str()).await?;
        parse_manga_page(&document, &base, page)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, _) = self.get_document(&Self::manga_url(&manga)).await?;
        let mut updated = parse_details(&document, &manga.url)?;
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: parse_chapters(&document)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self.get_document(&Self::chapter_url(chapter)).await?;
        Ok(document
            .select(&selector("div.text-center > img.max-w-full")?)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_attr(&base, image, "src")),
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

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = text.get(start..)?;
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
        .unwrap_or(raw.len());
    let digits = raw.get(..end)?;
    let scale = match raw
        .get(end..)?
        .trim_start()
        .chars()
        .next()
        .unwrap_or(' ')
        .to_ascii_lowercase()
    {
        'k' => 3,
        'm' => 6,
        'b' => 9,
        _ => 0,
    };
    if scale == 0 {
        return digits.replace([',', '.'], "").parse().ok();
    }
    let (whole, fraction) = digits.split_once([',', '.']).unwrap_or((digits, ""));
    let padded = format!("{fraction:0<scale$}");
    format!("{whole}{}", padded.get(..scale)?).parse().ok()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_dates_use_vietnam_time() {
        assert_eq!(parse_date(Some("2026-03-20 05:06:30")), 1_773_957_990_000);
        assert_eq!(parse_date(Some("2026-03-20T05:06:30")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn background_images_come_from_the_style_attribute() {
        let document = Html::parse_fragment(
            r#"<div class="cover" style="background-image: url('https://cdn.example/a.jpg')"></div>"#,
        );
        let element = document
            .select(&selector("div.cover").expect("selector"))
            .next();
        assert_eq!(
            element.and_then(background_image),
            Some("https://cdn.example/a.jpg".to_owned())
        );
    }

    #[test]
    fn urls_lose_the_domain() {
        assert_eq!(
            without_domain("https://cuutruyen.moe/truyen/higanjima"),
            "/truyen/higanjima"
        );
        assert_eq!(without_domain("/truyen/higanjima"), "/truyen/higanjima");
    }

    #[test]
    fn detects_password_gate_and_livewire_token() {
        let html = r#"
            <div wire:initial-data="{&quot;fingerprint&quot;:{&quot;name&quot;:&quot;enter-secret&quot;},&quot;serverMemo&quot;:{&quot;checksum&quot;:&quot;abc&quot;}}"></div>
            <script>window.livewire_token = 'tok123';</script>
        "#;
        let doc = Html::parse_document(html);
        let gate = find_password_gate(&doc).expect("gate");
        assert_eq!(
            gate.fingerprint.get("name").and_then(Value::as_str),
            Some("enter-secret")
        );
        assert_eq!(extract_livewire_token(&doc).as_deref(), Some("tok123"));
    }

    #[test]
    fn parses_info_rows_and_markdown_description() {
        let html = r#"
            <span class="grow text-lg">Test Manga</span>
            <div><span class="font-semibold">Tác giả:</span> <a href="/tac-gia/1">Author A</a>, <a href="/tac-gia/2">Author B</a></div>
            <div><span class="font-semibold">Thể loại:</span> <a href="/the-loai/1">Action</a> <a href="/the-loai/2">Drama</a></div>
            <div><span class="font-semibold">Tên khác:</span> <span>Alt Title</span></div>
            <div><span class="font-semibold">Nhóm dịch:</span> <a href="/nhom/1">Group One</a></div>
            <div><span class="font-semibold">Tình trạng:</span> <a href="/tim-kiem">Đang tiến hành</a></div>
            <div class="mg-plot"><p class="font-semibold">Giới thiệu</p><p>First line.</p><p>Second *line*.</p></div>
        "#;
        let doc = Html::parse_document(html);
        let manga = parse_details(&doc, "/truyen/test").expect("details");
        assert_eq!(manga.author.as_deref(), Some("Author A, Author B"));
        assert_eq!(manga.genre.as_deref(), Some("Action, Drama"));
        assert_eq!(manga.status, 1);
        assert_eq!(
            manga.description.as_deref(),
            Some(
                "First line.\n\nSecond \\*line\\*.\n\n**Tên khác:** Alt Title · **Nhóm dịch:** Group One"
            )
        );
    }
}
