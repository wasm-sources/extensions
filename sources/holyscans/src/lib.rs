#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{Datelike, FixedOffset, Months, NaiveDate, TimeZone};
use ext_common::api::{
    ChapterStats, ChapterThumbnail, ContentAccess, ContentRating, ExtraInfo, Fetched, Filter,
    FilterChange, MangaStats, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{comic_type_language, rating_from_scale};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://holyscans.com.tr";
const AJAX_URL: &str = "https://holyscans.com.tr/wp-admin/admin-ajax.php";
const SOURCE_ID: i64 = 5_655_539_211_698_234_342;
const NAME: &str = "Holy Scans";
const PREF_USERNAME: &str = "pref_username";
const PREF_PASSWORD: &str = "pref_password";
const HOST_OFFSET_SECONDS: i32 = 7 * 3600;

static CHAPTER_ID_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""chapter_id"\s*:\s*(\d+)"#).ok());
static LOAD_TIME_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""load_time"\s*:\s*(\d+)"#).ok());
static PAGE_TOKEN_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""page_token"\s*:\s*"([^"]+)""#).ok());
static NONCE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""nonce"\s*:\s*"([^"]+)""#).ok());

const GENRES: &[(&str, &str)] = &[
    ("Aksiyon", "aksiyon"),
    ("Doğaüstü", "dogaustu"),
    ("Dövüş Sanatları", "dovus-sanatlari"),
    ("Dram", "dram"),
    ("Fantazi", "fantazi"),
    ("Gender Bender", "gender-bender"),
    ("Gizem", "gizem"),
    ("Harem", "harem"),
    ("İsekai", "isekai"),
    ("Josei", "josei"),
    ("Kız Aşkı", "kiz-aski"),
    ("Komedi", "komedi"),
    ("Macera", "macera"),
    ("Okul", "okul"),
    ("Romantizm", "romantizm"),
    ("Seinen", "seinen"),
    ("Shoujo", "shoujo"),
    ("Shoujo Ai", "shoujo-ai"),
    ("Shounen", "shounen"),
    ("Slice Of Life", "slice-of-life"),
    ("Spor", "spor"),
    ("Tarihi", "tarihi"),
    ("Yaoi", "yaoi"),
    ("Yetişkin", "yetiskin"),
];

const TYPES: &[(&str, &str)] = &[
    ("Webtoon", "manhwa"),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
];

const STATUSES: &[(&str, &str)] = &[("Devam Ediyor", "ongoing"), ("Tamamlandı", "completed")];

#[derive(Deserialize)]
struct AjaxResponse {
    data: Option<AjaxData>,
}

#[derive(Deserialize)]
struct AjaxData {
    content: Option<String>,
    pagination: Option<String>,
}

#[derive(Deserialize)]
struct LiveSearchResponse {
    #[serde(default)]
    data: String,
}

#[derive(Deserialize)]
struct PagesResponse {
    data: Option<PagesData>,
}

#[derive(Deserialize)]
struct PagesData {
    #[serde(default)]
    urls: Vec<String>,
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

fn parse_series_status(document: &Html, badge: &str) -> Result<i32, SourceError> {
    if badge.contains("bırakıl") {
        return Ok(7);
    }
    if badge.contains("sezon finali") {
        return Ok(6);
    }
    if document
        .select(&selector(".hs-pill.completed")?)
        .next()
        .is_some()
    {
        return Ok(2);
    }
    Ok(i32::from(
        document
            .select(&selector(".hs-pill.ongoing")?)
            .next()
            .is_some(),
    ))
}

fn apply_series_meta(
    document: &Html,
    updated: &mut SManga,
    year: Option<String>,
) -> Result<(), SourceError> {
    updated.content_rating = document
        .select(&selector("[id$=AdultPopup]")?)
        .next()
        .map(|_| ContentRating::Adults);
    let votes = document
        .select(&selector(".vote-count")?)
        .next()
        .and_then(digits_count)
        .filter(|v| *v > 0)
        .and_then(|v| i32::try_from(v).ok());
    let rating_sel = selector(".rating-val")?;
    updated.rating = votes.and_then(|v| {
        let score = document
            .select(&rating_sel)
            .next()
            .and_then(|el| jsoup_text(el).replace(',', ".").parse::<f64>().ok())?;
        rating_from_scale(score, 5.0, Some(v))
    });
    if let Some(y) = year {
        updated.extra_info.push(ExtraInfo {
            label: "Çıkış Yılı".to_owned(),
            value: y,
        });
    }
    let stat_row = selector(".hs-stat-row")?;
    let value = selector(".val")?;
    updated.stats = MangaStats {
        views: first_containing(document, &stat_row, "görüntülenme")
            .and_then(|el| el.select(&value).next())
            .and_then(digits_count),
        likes: None,
        followers: first_containing(document, &stat_row, "kütüphane")
            .and_then(|el| el.select(&value).next())
            .and_then(digits_count),
    };
    let mut md = MarkdownDescription::default();
    if let Some(syn) = document.select(&selector(".hs-summary-content")?).next() {
        let html = syn.inner_html();
        let trimmed_html = html.split("<h3").next().unwrap_or(&html);
        md.description_html(trimmed_html, BASE_URL, false);
    }
    updated.description = md.build();
    Ok(())
}

fn digits_count(el: ElementRef<'_>) -> Option<i64> {
    let digits: String = jsoup_text(el)
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    digits.parse::<i64>().ok()
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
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

fn without_domain(url: &str) -> String {
    url.strip_prefix(BASE_URL)
        .map_or_else(|| url.to_owned(), str::to_owned)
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

fn base_url() -> Result<Url, SourceError> {
    Url::parse(BASE_URL).map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
}

fn form_body(pairs: &[(&str, &str)]) -> Vec<u8> {
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish()
        .into_bytes()
}

fn post_ajax(pairs: &[(&str, &str)]) -> Request {
    Request::post(AJAX_URL, form_body(pairs))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("X-Requested-With", "XMLHttpRequest")
}

fn parse_json<T: serde::de::DeserializeOwned>(response: &Response) -> Result<T, SourceError> {
    serde_json::from_str(&response.text()).map_err(|error| SourceError::Other(error.to_string()))
}

fn first_containing<'a>(
    document: &'a Html,
    row: &Selector,
    needle: &str,
) -> Option<ElementRef<'a>> {
    document
        .select(row)
        .find(|element| jsoup_text(*element).to_lowercase().contains(needle))
}

fn parse_ajax_manga_list(response: &Response) -> Result<MangasPage, SourceError> {
    let dto: AjaxResponse = parse_json(response)?;
    let content = dto.data.as_ref().and_then(|data| data.content.clone());
    let has_next_page = dto
        .data
        .as_ref()
        .and_then(|data| data.pagination.as_deref())
        .is_some_and(|pagination| pagination.contains("next page-numbers"));
    let document = Html::parse_fragment(content.as_deref().unwrap_or(""));
    let base = base_url()?;
    let cards = selector(".manga-card-v2")?;
    let title_link = selector(".mc-title a")?;
    let image_box_selector = selector(".mc-image-box")?;
    let image = selector(".mc-image-box img")?;
    let mut mangas = Vec::new();
    for card in document.select(&cards) {
        let mut manga = SManga::default();
        if let Some(link) = card.select(&title_link).next() {
            manga.url = without_domain(&abs_attr(&base, link, "href"));
            manga.title = Some(jsoup_text(link));
        } else {
            let image_box = card
                .select(&image_box_selector)
                .next()
                .ok_or_else(|| SourceError::Other("Manga kartı başlığı bulunamadı".to_owned()))?;
            manga.url = without_domain(&abs_attr(&base, image_box, "data-href"));
            let img = image_box
                .select(&image)
                .next()
                .ok_or_else(|| SourceError::Other("Manga kapağı bulunamadı".to_owned()))?;
            manga.title = Some(img.attr("alt").unwrap_or_default().to_owned());
        }
        manga.thumbnail_url = card
            .select(&image)
            .next()
            .map(|img| abs_attr(&base, img, "src"));
        mangas.push(manga);
    }
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn checked_ids(filters: &[FilterChange], position: i32, options: &[(&str, &str)]) -> Vec<String> {
    filters
        .iter()
        .filter(|change| change.position == position)
        .filter_map(|change| change.group_change.as_deref())
        .filter(|inner| inner.check_box_state == Some(true))
        .filter_map(|inner| {
            usize::try_from(inner.position)
                .ok()
                .and_then(|index| options.get(index))
                .map(|(_, id)| (*id).to_owned())
        })
        .collect()
}

fn checked_filter_ids(filters: &[FilterChange]) -> (Vec<String>, Vec<String>, Vec<String>) {
    (
        checked_ids(filters, 0, GENRES),
        checked_ids(filters, 1, TYPES),
        checked_ids(filters, 2, STATUSES),
    )
}

fn parse_relative_date(now_ms: i64, date_str: &str) -> i64 {
    let lower = date_str.to_lowercase();
    if lower.contains("yeni")
        || lower.contains("bugün")
        || lower.contains("saat")
        || lower.contains("dakika")
    {
        return now_ms;
    }
    let today = today_midnight(now_ms);
    if lower.contains("dün") {
        return today - 86_400_000;
    }
    let amount = lower
        .split(' ')
        .next()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(0);
    if lower.contains("gün") {
        return today - amount * 86_400_000;
    }
    if lower.contains("hafta") {
        return today - amount * 7 * 86_400_000;
    }
    if lower.contains("ay") {
        return shift_months(today, amount);
    }
    if lower.contains("yıl") {
        return shift_months(today, amount * 12);
    }
    0
}

fn host_offset() -> Option<FixedOffset> {
    FixedOffset::east_opt(HOST_OFFSET_SECONDS)
}

fn today_midnight(now_ms: i64) -> i64 {
    let Some(zone) = host_offset() else {
        return 0;
    };
    let Some(local) = zone.timestamp_millis_opt(now_ms).single() else {
        return 0;
    };
    local
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|midnight| zone.from_local_datetime(&midnight).earliest())
        .map_or(0, |value| value.timestamp_millis())
}

fn shift_months(midnight_ms: i64, months: i64) -> i64 {
    let (Some(zone), Ok(months)) = (host_offset(), u32::try_from(months)) else {
        return 0;
    };
    let Some(local) = zone.timestamp_millis_opt(midnight_ms).single() else {
        return 0;
    };
    let Some(date) = NaiveDate::from_ymd_opt(local.year(), local.month(), local.day())
        .and_then(|date| date.checked_sub_months(Months::new(months)))
        .and_then(|date| date.and_hms_opt(0, 0, 0))
    else {
        return 0;
    };
    zone.from_local_datetime(&date)
        .earliest()
        .map_or(0, |value| value.timestamp_millis())
}

fn regex_group(regex: Option<&Regex>, html: &str) -> Option<String> {
    regex?
        .captures(html)
        .and_then(|captures| captures.get(1))
        .map(|value| value.as_str().to_owned())
}

pub struct Holyscans {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl Holyscans {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn build_preferences() -> Vec<Preference> {
        vec![
            Preference::EditTextPreference {
                key: Some(PREF_USERNAME.to_owned()),
                title: Some("Kullanıcı Adı / E-posta".to_owned()),
                summary: Some("Gizli kapakları ve bölümleri görebilmek için gereklidir. Hesabınız yoksa site üzerinden oluşturabilirsiniz.".to_owned()),
                visible: true,
                enabled: true,
                current_value: None,
                default: None,
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
            Preference::EditTextPreference {
                key: Some(PREF_PASSWORD.to_owned()),
                title: Some("Şifre".to_owned()),
                summary: Some("Hesabınızın şifresi.".to_owned()),
                visible: true,
                enabled: true,
                current_value: None,
                default: None,
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
        ]
    }

    async fn live_search(&self, query: &str) -> Result<MangasPage, SourceError> {
        let request = post_ajax(&[("action", "holy_live_search"), ("keyword", query)]);
        let response = self.net.send(request).await?.success()?;
        let dto: LiveSearchResponse = parse_json(&response)?;
        let document = Html::parse_fragment(&dto.data);
        let base = base_url()?;
        let item = selector("a.holy-live-result-item")?;
        let span = selector("span")?;
        let img = selector("img")?;
        let mangas = document
            .select(&item)
            .map(|element| SManga {
                url: without_domain(&abs_attr(&base, element, "href")),
                title: Some(
                    element
                        .select(&span)
                        .map(jsoup_text)
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
                thumbnail_url: Some(
                    element
                        .select(&img)
                        .find_map(|image| image.attr("src"))
                        .map_or_else(String::new, |raw| resolve_url(&base, raw)),
                ),
                ..SManga::default()
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn details(&self, manga: &SManga) -> Result<(SManga, Vec<SChapter>), SourceError> {
        let response = self
            .net
            .send(Request::get(Self::manga_url(manga)))
            .await?
            .success()?;
        let base = base_url()?;
        let document = Html::parse_document(&response.text());
        let mut updated = manga.clone();
        let title = document
            .select(&selector("h1.hs-title")?)
            .next()
            .map(jsoup_text)
            .filter(|title| !title.is_empty())
            .ok_or_else(|| SourceError::Other("Manga başlığı bulunamadı".to_owned()))?;
        let alt_titles: Vec<String> = document
            .select(&selector(".hs-subtitle")?)
            .next()
            .map(jsoup_text)
            .map_or_default(|raw| {
                raw.split(", ")
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != title.as_str())
                    .map(str::to_owned)
                    .collect()
            });
        updated.title = Some(title);
        updated.alt_titles = alt_titles;
        updated.thumbnail_url = document
            .select(&selector(".hs-cover img")?)
            .next()
            .map(|img| abs_attr(&base, img, "src"))
            .filter(|src| !src.is_empty() && !src.ends_with("locked-cover.png"))
            .or_else(|| manga.thumbnail_url.clone());
        let row = selector(".hs-info-row")?;
        let value = selector(".val")?;
        let info_row = |needle: &str| {
            first_containing(&document, &row, needle)
                .and_then(|element| element.select(&value).next())
                .map(jsoup_text)
                .filter(|v| !v.is_empty())
        };
        updated.author = info_row("yazar");
        updated.artist = info_row("çizer");
        let kind = info_row("tür");
        let mut genres: Vec<String> = kind.clone().into_iter().collect();
        genres.extend(document.select(&selector(".hs-genres a")?).map(jsoup_text));
        updated.genre = (!genres.is_empty()).then(|| genres.join(", "));
        updated.genres = genres;
        updated.original_language = kind
            .as_deref()
            .and_then(|k| {
                if k == "Webtoon" {
                    Some("ko")
                } else {
                    comic_type_language(k)
                }
            })
            .map(str::to_owned);
        let badge = document
            .select(&selector(".hs-badge")?)
            .next()
            .map_or_default(|el| jsoup_text(el).to_lowercase());
        updated.status = parse_series_status(&document, &badge)?;
        apply_series_meta(&document, &mut updated, info_row("çıkış yılı"))?;
        updated.initialized = true;
        let chapters = self.parse_chapters(&document)?;
        Ok((updated, chapters))
    }

    fn parse_chapters(&self, document: &Html) -> Result<Vec<SChapter>, SourceError> {
        let base = base_url()?;
        let members_only = document
            .select(&selector("[id$=-private-overlay]")?)
            .next()
            .is_some();
        let item =
            selector("#manga-chapter-list .ch-list-item, .manga-chapter-list-wrap .ch-list-item")?;
        let title = selector(".ch-title")?;
        let date = selector(".ch-date")?;
        let thumb_sel = selector("img.ch-thumb")?;
        let coin_sel = selector(".ch-coin-price")?;
        let views_sel = selector(".ch-views")?;
        let mut chapters = Vec::new();
        for element in document.select(&item) {
            let url = without_domain(&abs_attr(&base, element, "href"));
            let chapter_name = element
                .select(&title)
                .next()
                .map(own_text)
                .filter(|name| !name.is_empty())
                .ok_or_else(|| SourceError::Other("Bölüm adı bulunamadı".to_owned()))?;
            let locked = element
                .attr("class")
                .is_some_and(|classes| classes.split(' ').any(|class| class == "ch-locked"));
            let content_access = if members_only || locked {
                ContentAccess::Locked
            } else {
                ContentAccess::Open
            };
            let date_text = element.select(&date).next().map_or_default(jsoup_text);
            let thumbnail = element
                .select(&thumb_sel)
                .next()
                .map(|img| abs_attr(&base, img, "src"))
                .and_then(|u| ChapterThumbnail::clamped(u, 1.0));
            let note = element
                .select(&coin_sel)
                .next()
                .map(|el| format!("{} coin", jsoup_text(el)));
            let views = element.select(&views_sel).next().and_then(digits_count);
            chapters.push(SChapter {
                url,
                name: chapter_name,
                date_upload: parse_relative_date((self.now)(), &date_text),
                thumbnail,
                content_access,
                note,
                stats: ChapterStats { views, likes: None },
                ..SChapter::default()
            });
        }
        Ok(chapters)
    }
}

#[async_trait]
impl Source for Holyscans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let group = |name: &str, options: &[(&str, &str)]| Filter::Group {
            name: name.to_owned(),
            filters: options
                .iter()
                .map(|(label, _)| Filter::CheckBox {
                    name: (*label).to_owned(),
                    default: false,
                })
                .collect(),
        };
        Ok(vec![
            group("Türler", GENRES),
            group("Seri Tipi", TYPES),
            group("Durum", STATUSES),
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Self::build_preferences())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Self::build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let request = post_ajax(&[
            ("action", "filter_manga_archive"),
            ("paged", &page.to_string()),
        ]);
        let response = self.net.send(request).await?.success()?;
        parse_ajax_manga_list(&response)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.is_empty() {
            return self.live_search(query).await;
        }
        let (genres, types, statuses) = checked_filter_ids(filters);
        let page = page.to_string();
        let mut pairs: Vec<(&str, &str)> =
            vec![("action", "filter_manga_archive"), ("paged", page.as_str())];
        for genre in &genres {
            pairs.push(("genres[]", genre.as_str()));
        }
        for kind in &types {
            pairs.push(("types[]", kind.as_str()));
        }
        for status in &statuses {
            pairs.push(("statuses[]", status.as_str()));
        }
        let response = self.net.send(post_ajax(&pairs)).await?.success()?;
        parse_ajax_manga_list(&response)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (mut updated, parsed_chapters) = self.details(&manga).await?;
        if fetch_details {
            updated.initialized = true;
        } else {
            updated = manga;
        }
        Ok(MangaUpdate {
            manga: updated,
            chapters: if fetch_chapters {
                parsed_chapters
            } else {
                chapters
            },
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
        let chapter_url = Self::chapter_url(chapter);
        let response = self.net.send(Request::get(&chapter_url)).await?.success()?;
        let html = response.text();
        let chapter_id = regex_group(CHAPTER_ID_RE.as_ref(), &html).ok_or_else(|| {
            SourceError::Other("Bu bölüm kilitli (VIP/coin), WebView üzerinden açın".to_owned())
        })?;
        let load_time = regex_group(LOAD_TIME_RE.as_ref(), &html)
            .ok_or_else(|| SourceError::Other("load_time bulunamadı".to_owned()))?;
        let page_token = regex_group(PAGE_TOKEN_RE.as_ref(), &html)
            .ok_or_else(|| SourceError::Other("page_token bulunamadı".to_owned()))?;
        let nonce = regex_group(NONCE_RE.as_ref(), &html)
            .ok_or_else(|| SourceError::Other("nonce bulunamadı".to_owned()))?;
        let request = post_ajax(&[
            ("action", "holy_get_chapter_images"),
            ("nonce", nonce.as_str()),
            ("chapter_id", chapter_id.as_str()),
            ("load_time", load_time.as_str()),
            ("page_token", page_token.as_str()),
        ]);
        let response = self.net.send(request).await?.success()?;
        let dto: PagesResponse = parse_json(&response)?;
        Ok(dto
            .data
            .map_or_default(|data| data.urls)
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: chapter.url.clone(),
                image_url: Some(url),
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
            .send(Request::get(&url).header("Referer", format!("{BASE_URL}{}", page.url)))
            .await?
            .success()?
            .into_fetched();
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
    fn relative_dates_use_local_midnights() {
        let now = 1_796_607_850_626;
        assert_eq!(parse_relative_date(now, "YENİ"), now);
        assert_eq!(parse_relative_date(now, "1 hafta önce"), 1_795_971_600_000);
        assert_eq!(parse_relative_date(now, "2 gün önce"), 1_796_403_600_000);
        assert_eq!(parse_relative_date(now, "dün"), 1_796_490_000_000);
        assert_eq!(parse_relative_date(now, "1 ay önce"), 1_793_984_400_000);
        assert_eq!(parse_relative_date(now, "3 yıl önce"), 1_701_882_000_000);
        assert_eq!(parse_relative_date(now, "12 Aralık 2020"), 0);
    }

    #[test]
    fn checked_filters_keep_their_ids() {
        let changes = vec![
            FilterChange {
                position: 0,
                group_change: Some(Box::new(FilterChange {
                    position: 3,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: 1,
                group_change: Some(Box::new(FilterChange {
                    position: 0,
                    check_box_state: Some(false),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                group_change: Some(Box::new(FilterChange {
                    position: 1,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ];
        assert_eq!(
            checked_filter_ids(&changes),
            (
                vec!["dram".to_owned()],
                Vec::new(),
                vec!["completed".to_owned()]
            )
        );
    }

    #[test]
    fn form_bodies_match_okhttp_encoding() {
        let body = String::from_utf8(form_body(&[
            ("action", "filter_manga_archive"),
            ("paged", "2"),
            ("genres[]", "slice-of-life"),
        ]))
        .expect("utf8");
        assert_eq!(
            body,
            "action=filter_manga_archive&paged=2&genres%5B%5D=slice-of-life"
        );
    }
}
