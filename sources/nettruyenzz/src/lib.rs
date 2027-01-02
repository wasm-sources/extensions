mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Months};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::element_to_markdown;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://nettruyen.com.co";
const SOURCE_ID: i64 = 5_943_473_010_697_489_064;
const NAME: &str = "NetTruyenZZ (unoriginal)";
const ALL_GENRES: &str = "truyen-tranh";
const SEO_SUMMARY: &str = "được cập nhật nhanh và đầy đủ nhất tại";
const OVERRIDE_BASE_URL_PREF: &str = "overrideBaseUrl";
const GENRE_FILTER_POSITION: i32 = 1;
const SORT_FILTER_POSITION: i32 = 2;

const SORTS: &[(&str, &str)] = &[("Mới cập nhật", ""), ("Mới đăng", "new")];

const GENRES: &[(&str, &str)] = &[
    ("Tất cả", "truyen-tranh"),
    ("15+", "15"),
    ("16+", "16"),
    ("18+", "truyen-tranh-18"),
    ("Action", "action"),
    ("Adaptation", "adaptation"),
    ("Adult", "adult"),
    ("Adventure", "adventure"),
    ("Aliens", "aliens"),
    ("Anime", "anime"),
    ("Boy Love", "boy-love"),
    ("Chuyển Sinh", "chuyen-sinh"),
    ("Comedy", "comedy"),
    ("Comic", "comic"),
    ("Cooking", "cooking"),
    ("Crime", "crime"),
    ("Crossdress", "crossdress"),
    ("Cổ Trang", "co-trang"),
    ("Cổ Đại", "co-dai"),
    ("Doujinshi", "doujinshi"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Fantasy", "fantasy"),
    ("Full Color", "full-color"),
    ("Gender Bender", "gender-bender"),
    ("Giả Tưởng", "gia-tuong"),
    ("Gore", "gore"),
    ("HangTruyen", "hangtruyen"),
    ("Harem", "harem"),
    ("Historical", "historical"),
    ("Hiện Đại", "hien-dai"),
    ("Horror", "horror"),
    ("Huyền Bí", "huyen-bi"),
    ("Huyền Huyễn", "huyen-huyen"),
    ("Hành Động", "hanh-dong"),
    ("Isekai", "isekai"),
    ("Josei", "josei"),
    ("Live action", "live-action"),
    ("Mafia", "mafia"),
    ("Magic", "magic"),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
    ("Manhwa", "manhwa"),
    ("Martial Arts", "martial-arts"),
    ("Mature", "mature"),
    ("Mecha", "mecha"),
    ("Mystery", "mystery"),
    ("NTR", "ntr"),
    ("Ngôn Tình", "ngon-tinh"),
    ("Ngọt", "ngot"),
    ("Ninja", "ninja"),
    ("One shot", "one-shot"),
    ("Phiêu Lưu", "phieu-luu"),
    ("Phép Thuật", "phep-thuat"),
    ("Psychological", "psychological"),
    ("Romance", "romance"),
    ("School Life", "school-life"),
    ("Sci-fi", "sci-fi"),
    ("Seinen", "seinen"),
    ("Sexual Violence", "sexual-violence"),
    ("Shoujo", "shoujo"),
    ("Shoujo Ai", "shoujo-ai"),
    ("Shounen", "shounen"),
    ("Shounen Ai", "shounen-ai"),
    ("Siêu Nhiên", "sieu-nhien"),
    ("Slice of Life", "slice-of-life"),
    ("Smut", "smut"),
    ("Soft Yaoi", "soft-yaoi"),
    ("Soft Yuri", "soft-yuri"),
    ("Sports", "sports"),
    ("Superhero", "superhero"),
    ("Supernatural", "supernatural"),
    ("Thiếu Nhi", "thieu-nhi"),
    ("Thriller", "thriller"),
    ("Tragedy", "tragedy"),
    ("Trinh Thám", "trinh-tham"),
    ("Truyện Màu", "truyen-mau"),
    ("Truyện scan", "truyen-scan"),
    ("Trọng Sinh", "trong-sinh"),
    ("Tu Tiên", "tu-tien"),
    ("Tình Cảm", "tinh-cam"),
    ("Tạp Chí Truyện Tranh", "tap-chi-truyen-tranh"),
    ("Video Games", "video-games"),
    ("Villainess", "villainess"),
    ("Việt Nam", "viet-nam"),
    ("Webtoon", "webtoon"),
    ("Xuyên Không", "xuyen-khong"),
    ("Yaoi", "yaoi"),
    ("Yuri", "yuri"),
    ("Zombies", "zombies"),
    ("kinh dị", "kinh-di"),
    ("oneshot", "oneshot"),
    ("web comic", "web-comic"),
    ("Âu Cổ", "au-co"),
    ("Đam Mỹ", "dam-my"),
    ("đời thường", "doi-thuong"),
];

static BACKGROUND_IMAGE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"url\('([^']+)'\)").ok());
static RELATIVE_DATE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d+)\s*(giây|phút|giờ|ngày|tuần|tháng|năm)").ok());

#[derive(Deserialize)]
struct ChapterListDto {
    chapters: Vec<ChapterDto>,
    has_more: bool,
}

#[derive(Deserialize)]
struct ChapterDto {
    name: Option<String>,
    slug: String,
    chapter_index: String,
    updated_at_human: Option<String>,
}

impl ChapterDto {
    fn to_schapter(&self, series_slug: &str, now_ms: i64) -> SChapter {
        let name = self
            .name
            .as_deref()
            .filter(|name| !name.is_empty())
            .map_or_else(
                || {
                    format!(
                        "Chapter {}",
                        self.chapter_index
                            .strip_suffix(".00")
                            .unwrap_or(&self.chapter_index)
                    )
                },
                str::to_owned,
            );
        SChapter {
            chapter_number: self.chapter_index.parse().unwrap_or(-1.0),
            number: self
                .chapter_index
                .parse::<f64>()
                .ok()
                .map(ext_common::metadata::chapter_number_string),
            url: format!("/{series_slug}/{}", self.slug),
            name,
            date_upload: parse_relative_date(self.updated_at_human.as_deref(), now_ms),
            ..SChapter::default()
        }
    }
}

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

pub struct NetTruyenZZ {
    info: SourceInfo,
    net: Net,
    now: Clock,
    settings: Settings,
}

impl NetTruyenZZ {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            net,
            now,
            settings: Settings::new(),
        }
    }

    fn base_url(&self) -> String {
        self.settings.base_url()
    }

    fn now_ms(&self) -> i64 {
        (self.now)()
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.base_url(), chapter.url)
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn get_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(url).await?;
        let links = selector("article.manga-card a.manga-link")?;
        let mut mangas = Vec::new();
        for link in document.select(&links) {
            mangas.push(SManga {
                url: url_path(&abs_url(&base, link, "href")),
                title: link
                    .select(&selector(".manga-title")?)
                    .next()
                    .map(jsoup_text),
                thumbnail_url: link
                    .select(&selector(".cover-bg")?)
                    .next()
                    .map(|cover| background_image(cover, &self.base_url())),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: document
                .select(&selector("a.page-link[rel=next]")?)
                .next()
                .is_some(),
        })
    }

    fn parse_details(manga: &mut SManga, document: &Html, base: &Url) -> Result<(), SourceError> {
        let title = document
            .select(&selector("h1.manga-main-title")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing h1.manga-main-title".to_owned()))?;
        manga.title = Some(jsoup_text(title));
        manga.thumbnail_url = document
            .select(&selector("img.cover-img")?)
            .next()
            .map(|cover| abs_url(base, cover, "src"));
        let genres: Vec<String> = document
            .select(&selector(".genre-tags a.genre-tag")?)
            .map(jsoup_text)
            .collect();
        manga.original_language = genres
            .iter()
            .find_map(|v| ext_common::metadata::comic_type_language(v))
            .map(str::to_owned);
        manga.content_rating = genres
            .iter()
            .any(|v| {
                matches!(
                    v.to_lowercase().as_str(),
                    "adult" | "18+" | "smut" | "nsfw" | "sexual violence"
                )
            })
            .then_some(ext_common::api::ContentRating::Adults);
        manga.genres = genres;
        manga.extra_info = [
            ("Số chương", stat_value(document, "Số chương")?),
            ("Cập nhật", stat_value(document, "Cập nhật")?),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            Some(ext_common::api::ExtraInfo {
                label: label.into(),
                value: value.filter(|v| !v.trim().is_empty())?,
            })
        })
        .collect();
        manga.status = status(document)?;
        let summary = document
            .select(&selector(".panel-text")?)
            .next()
            .filter(|panel| !jsoup_text(*panel).contains(SEO_SUMMARY));
        manga.description = summary.map(|panel| element_to_markdown(panel, base));
        manga.initialized = true;
        Ok(())
    }

    fn parse_chapter_rows(
        document: &Html,
        base: &Url,
        now_ms: i64,
    ) -> Result<(Vec<SChapter>, Option<i32>), SourceError> {
        let rows = selector("#chapter-list a.chapter-row")?;
        let mut chapters = Vec::new();
        for row in document.select(&rows) {
            let name = row
                .select(&selector(".chapter-title")?)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing .chapter-title".to_owned()))?;
            chapters.push(SChapter {
                chapter_number: row
                    .attr("data-chapter-index")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(-1.0),
                number: row
                    .attr("data-chapter-index")
                    .and_then(|v| v.parse().ok())
                    .map(ext_common::metadata::chapter_number_string),
                url: url_path(&abs_url(base, row, "href")),
                name,
                date_upload: parse_relative_date(
                    row.select(&selector(".chapter-time")?)
                        .next()
                        .map(jsoup_text)
                        .as_deref(),
                    now_ms,
                ),
                ..SChapter::default()
            });
        }
        let page = match document.select(&selector("#load-more-btn")?).next() {
            Some(button) => Some(
                button
                    .attr("data-page")
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| SourceError::Other("missing data-page".to_owned()))?
                    .parse::<i32>()
                    .map_err(|error| SourceError::Other(error.to_string()))?,
            ),
            None => None,
        };
        Ok((chapters, page))
    }

    async fn load_more_chapters(
        &self,
        chapters: &mut Vec<SChapter>,
        slug: &str,
        manga_url: &str,
        mut page: Option<i32>,
    ) -> Result<(), SourceError> {
        let now_ms = self.now_ms();
        while let Some(current) = page {
            let url = chapters_api_url(&self.base_url(), slug, current)?;
            let request = Request::get(url).header("Referer", manga_url.to_owned());
            let response = self.net.send(request).await?.success()?;
            let result: ChapterListDto = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            chapters.extend(
                result
                    .chapters
                    .iter()
                    .map(|chapter| chapter.to_schapter(slug, now_ms)),
            );
            page = result.has_more.then_some(current + 1);
        }
        Ok(())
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

#[async_trait]
impl Source for NetTruyenZZ {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Thể loại không áp dụng khi tìm kiếm".to_owned(),
            },
            Filter::Select {
                name: "Thể loại".to_owned(),
                values: GENRES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Sắp xếp".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let url =
            Url::parse(&self.base_url()).map_err(|error| SourceError::Other(error.to_string()))?;
        let (document, base) = self.get_document(url.to_string()).await?;
        let items = selector(".rank-list a.rank-item")?;
        let mut mangas = Vec::new();
        for item in document.select(&items) {
            let title = item
                .select(&selector(".rank-name")?)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing .rank-name".to_owned()))?;
            mangas.push(SManga {
                url: url_path(&abs_url(&base, item, "href")),
                title: Some(title),
                thumbnail_url: item
                    .select(&selector(".rank-thumb")?)
                    .next()
                    .map(|thumb| background_image(thumb, &self.base_url())),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = list_url(&self.base_url(), page, "", ALL_GENRES, "")?;
        self.get_list(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genre = selected_value(filters, GENRE_FILTER_POSITION, GENRES);
        let sort = selected_value(filters, SORT_FILTER_POSITION, SORTS);
        let url = list_url(&self.base_url(), page, query.trim(), &genre, &sort)?;
        self.get_list(url).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_url = self.manga_url(&manga);
        let (mut parsed, page) = {
            let (document, base) = self.get_document(manga_url.clone()).await?;
            Self::parse_details(&mut manga, &document, &base)?;
            if !fetch_chapters {
                return Ok(MangaUpdate {
                    manga,
                    chapters,
                    related: None,
                });
            }
            Self::parse_chapter_rows(&document, &base, self.now_ms())?
        };
        let slug = manga.url.strip_prefix('/').unwrap_or(&manga.url).to_owned();
        self.load_more_chapters(&mut parsed, &slug, &manga_url, page)
            .await?;
        Ok(MangaUpdate {
            manga,
            chapters: parsed,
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
        let (document, base) = self.get_document(self.chapter_url(chapter)).await?;
        Ok(document
            .select(&selector(".pages figure.page img")?)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_source(&base, image)),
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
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

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn url_path(url: &str) -> String {
    Url::parse(url).map_or_else(|_| url.to_owned(), |parsed| parsed.path().to_owned())
}

fn image_source(base: &Url, image: ElementRef<'_>) -> String {
    let lazy = abs_url(base, image, "data-src");
    if lazy.is_empty() {
        abs_url(base, image, "src")
    } else {
        lazy
    }
}

fn background_image(element: ElementRef<'_>, base_url: &str) -> String {
    let style = element.attr("style").unwrap_or_default();
    let Some(url) = BACKGROUND_IMAGE
        .as_ref()
        .and_then(|regex| regex.captures(style))
        .and_then(|caps| caps.get(1))
        .map(|matched| matched.as_str().to_owned())
    else {
        return String::new();
    };
    Url::parse(base_url).map_or_else(
        |_| url.clone(),
        |base| base.join(&url).map_or_else(|_| url.clone(), Into::into),
    )
}

fn stat_value(document: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let rows = selector(".stats-card .stat-row")?;
    let keys = selector(".stat-k")?;
    let values = selector(".stat-v")?;
    let value = document
        .select(&rows)
        .find(|row| row.select(&keys).next().map(jsoup_text).as_deref() == Some(label))
        .and_then(|row| row.select(&values).next())
        .map(jsoup_text)
        .filter(|value| !value.is_empty());
    Ok(value)
}
fn status(document: &Html) -> Result<i32, SourceError> {
    Ok(
        match stat_value(document, "Tình trạng")?
            .as_deref()
            .map(str::to_lowercase)
            .as_deref()
        {
            Some("tạm ngưng") => 6,
            Some("đang tiến hành") => 1,
            Some("đã hoàn thành") => 2,
            _ => 0,
        },
    )
}

fn parse_relative_date(text: Option<&str>, now_ms: i64) -> i64 {
    let Some(captures) = text.and_then(|text| RELATIVE_DATE.as_ref()?.captures(text)) else {
        return 0;
    };
    let (Some(amount), Some(unit)) = (captures.get(1), captures.get(2)) else {
        return 0;
    };
    let Ok(amount) = amount.as_str().parse::<u32>() else {
        return 0;
    };
    let Some(now) = DateTime::from_timestamp_millis(now_ms) else {
        return 0;
    };
    let shifted = match unit.as_str() {
        "giây" => now.checked_sub_signed(chrono::TimeDelta::seconds(i64::from(amount))),
        "phút" => now.checked_sub_signed(chrono::TimeDelta::minutes(i64::from(amount))),
        "giờ" => now.checked_sub_signed(chrono::TimeDelta::hours(i64::from(amount))),
        "ngày" => now.checked_sub_signed(chrono::TimeDelta::days(i64::from(amount))),
        "tuần" => now.checked_sub_signed(chrono::TimeDelta::weeks(i64::from(amount))),
        "tháng" => now.checked_sub_months(Months::new(amount)),
        "năm" => now.checked_sub_months(Months::new(amount.saturating_mul(12))),
        _ => None,
    };
    shifted.map_or(0, |date| date.timestamp_millis())
}

fn list_url(
    base_url: &str,
    page: i32,
    query: &str,
    genre: &str,
    sort: &str,
) -> Result<String, SourceError> {
    let mut url = Url::parse(base_url).map_err(|error| SourceError::Other(error.to_string()))?;
    let segment = if query.is_empty() { genre } else { ALL_GENRES };
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("cannot build path".to_owned()))?
        .push(segment);
    let mut params = Vec::new();
    if !query.is_empty() {
        params.push(("q", query.to_owned()));
    }
    if !sort.is_empty() {
        params.push(("sort", sort.to_owned()));
    }
    if page > 1 {
        params.push(("page", page.to_string()));
    }
    if !params.is_empty() {
        url.query_pairs_mut().extend_pairs(params);
    }
    Ok(url.to_string())
}

fn chapters_api_url(base_url: &str, slug: &str, page: i32) -> Result<String, SourceError> {
    let mut url = Url::parse(base_url).map_err(|error| SourceError::Other(error.to_string()))?;
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("cannot build path".to_owned()))?
        .extend(["api", "series", slug, "chapters"]);
    url.query_pairs_mut().append_pair("p", &page.to_string());
    Ok(url.to_string())
}

fn selected_value(filters: &[FilterChange], position: i32, options: &[(&str, &str)]) -> String {
    let index = filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    options
        .get(index)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

#[cfg(test)]
mod tests {
    use scraper::Element;

    use super::*;

    const NOW: i64 = 1_700_000_000_000;

    #[test]
    fn relative_dates_subtract_the_stated_unit() {
        assert_eq!(
            parse_relative_date(Some("8 tháng trước"), NOW),
            DateTime::from_timestamp_millis(NOW)
                .and_then(|now| now.checked_sub_months(Months::new(8)))
                .map_or(0, |date| date.timestamp_millis())
        );
        assert_eq!(
            parse_relative_date(Some("13 giờ trước"), NOW),
            NOW - 13 * 3_600_000
        );
        assert_eq!(
            parse_relative_date(Some("2 tuần trước"), NOW),
            NOW - 14 * 86_400_000
        );
        assert_eq!(parse_relative_date(Some(""), NOW), 0);
        assert_eq!(parse_relative_date(None, NOW), 0);
    }

    #[test]
    fn list_urls_keep_the_query_first() {
        assert_eq!(
            list_url(DEFAULT_BASE_URL, 1, "abc", "truyen-tranh", "").unwrap(),
            "https://nettruyen.com.co/truyen-tranh?q=abc"
        );
        assert_eq!(
            list_url(DEFAULT_BASE_URL, 2, "abc", "truyen-tranh", "").unwrap(),
            "https://nettruyen.com.co/truyen-tranh?q=abc&page=2"
        );
        assert_eq!(
            list_url(DEFAULT_BASE_URL, 1, "", "action", "").unwrap(),
            "https://nettruyen.com.co/action"
        );
        assert_eq!(
            list_url(DEFAULT_BASE_URL, 1, "", ALL_GENRES, "new").unwrap(),
            "https://nettruyen.com.co/truyen-tranh?sort=new"
        );
    }

    #[test]
    fn chapter_api_urls_use_add_path_segments() {
        assert_eq!(
            chapters_api_url(DEFAULT_BASE_URL, "some-series", 2).unwrap(),
            "https://nettruyen.com.co/api/series/some-series/chapters?p=2"
        );
    }

    #[test]
    fn chapter_names_fall_back_to_the_index() {
        let chapter = ChapterDto {
            name: None,
            slug: "chapter-7".to_owned(),
            chapter_index: "7.00".to_owned(),
            updated_at_human: None,
        };
        let parsed = chapter.to_schapter("series", NOW);
        assert_eq!(parsed.url, "/series/chapter-7");
        assert_eq!(parsed.name, "Chapter 7");
        assert_eq!(parsed.date_upload, 0);
    }

    #[test]
    fn custom_urls_are_sanitized_to_their_origin() {
        let settings = Settings::new();
        settings.set(
            0,
            PrefValue::Text("https://mirror.example:8443/manga/a".to_owned()),
        );
        assert_eq!(settings.base_url(), "https://mirror.example:8443");
        settings.set(0, PrefValue::Text("   ".to_owned()));
        assert_eq!(settings.base_url(), DEFAULT_BASE_URL);
    }

    #[test]
    fn background_images_are_resolved_against_the_base_url() {
        let fragment = Html::parse_fragment(
            r#"<div class="cover-bg" style="background-image: url('/storage/a.png')"></div>"#,
        );
        let element = fragment.root_element();
        let card = element.first_element_child().unwrap();
        assert_eq!(
            background_image(card, "https://nettruyen.com.co"),
            "https://nettruyen.com.co/storage/a.png"
        );
    }
}
