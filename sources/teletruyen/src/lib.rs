mod html;
mod settings;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    ContentRating, ExtraInfo, Fetched, Filter, FilterChange, MangaStats, MangaUpdate, MangasPage,
    Page, PrefValue, Preference, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::metadata::{comic_type_language, rating_from_scale};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Element, ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::html::{abs_url, jsoup_text, parse_selector};
use crate::settings::Settings;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://teletruyen.com";
const SOURCE_ID: i64 = 7_833_855_011_739_264_901;
const VIETNAM_OFFSET_SECONDS: i32 = 7 * 60 * 60;
const OLD_IMAGE_HOSTS: &[&str] = &["imgvip.site", "anhtruyen.site", "imgmoi.store"];
const ADULT_TAGS: &[&str] = &["18+", "19+", "21+"];
const PLACEHOLDERS: &[&str] = &["", "đang cập nhật", "chưa cập nhật", "không có"];
const LIST_OPTIONS: &[(&str, &str)] = &[
    ("Xem nhiều", "danh-sach/xem-nhieu"),
    ("Mới cập nhật", "danh-sach/truyen-moi-cap-nhat"),
    ("Mới đăng", "danh-sach/truyen-tranh-moi"),
    ("Trọn bộ", "danh-sach/tron-bo"),
];

static RATING_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([\d.]+) .* ([1-9]\d*) đánh giá").ok());
static COUNT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(\d[\d.,]*)\s*(?:([KMB])\b)?").ok());

pub struct TeleTruyen {
    info: SourceInfo,
    net: Net,
    settings: Settings,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

impl TeleTruyen {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "TeleTruyen".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("TeleTruyen ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            settings: Settings::new(BASE_URL),
            genres: Mutex::new(None),
        }
    }

    fn base_url(&self) -> String {
        self.settings.base_url()
    }

    fn document(url: &str) -> Result<Url, SourceError> {
        Url::parse(url).map_err(|error| SourceError::Other(format!("invalid url: {error}")))
    }

    fn cached_genres(&self) -> Option<Vec<(String, String)>> {
        self.genres
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Self::document(&response.url)?;
        Ok((doc, base))
    }

    async fn fetch_manga_list(
        &self,
        path: &str,
        page: i32,
        query: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let base_url = self.base_url();
        let url = match query {
            Some(keyword) => format!(
                "{base_url}/{path}?keyword={}&page={page}",
                encode_url(keyword)
            ),
            None => format!("{base_url}/{path}?page={page}"),
        };
        let (doc, doc_base) = self.get_doc(url).await?;
        parse_manga_list(&doc, &doc_base, &base_url)
    }
}

fn encode_url(value: &str) -> String {
    form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

fn is_placeholder(text: &str) -> bool {
    PLACEHOLDERS.contains(&text.to_lowercase().as_str())
}

fn parse_count(raw: &str) -> Option<i64> {
    let captures = COUNT_RE.as_ref()?.captures(raw)?;
    let number = captures.get(1)?.as_str();
    let suffix = captures.get(2).map(|m| m.as_str().to_ascii_uppercase());
    let multiplier = match suffix.as_deref() {
        Some("K") => 1_000.0,
        Some("M") => 1_000_000.0,
        Some("B") => 1_000_000_000.0,
        _ => {
            let digits: String = number.chars().filter(char::is_ascii_digit).collect();
            return digits.parse::<i64>().ok();
        }
    };
    let scaled = number.replace(',', ".").parse::<f64>().ok()? * multiplier;
    if !scaled.is_finite() {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "count value is finite"
    )]
    Some(scaled.round() as i64)
}

fn cover_url(base_url: &str, image: ElementRef<'_>) -> Option<String> {
    let raw = image.attr("data-src")?.trim();
    if raw.is_empty() {
        return None;
    }
    let after = raw.split_once("/storage/").map_or(raw, |(_, rest)| rest);
    if after.starts_with("http") {
        Some(after.to_owned())
    } else {
        Some(format!("{base_url}/storage/{after}"))
    }
}

fn manga_from_element(
    element: ElementRef<'_>,
    base: &Url,
    base_url: &str,
) -> Result<Option<SManga>, SourceError> {
    let link_sel = parse_selector("a")?;
    let title_sel = parse_selector("h3.comic-title")?;
    let img_sel = parse_selector("img")?;
    let Some(link) = element.select(&link_sel).next() else {
        return Ok(None);
    };
    let Some(title) = element.select(&title_sel).next() else {
        return Ok(None);
    };
    let href = abs_url(base, link, "href");
    let slug = Url::parse(&href)
        .ok()
        .and_then(|u| {
            u.path_segments()
                .and_then(|mut s| s.next().map(str::to_owned))
        })
        .unwrap_or_default();
    Ok(Some(SManga {
        url: format!("/{slug}"),
        title: Some(jsoup_text(title)),
        thumbnail_url: element
            .select(&img_sel)
            .next()
            .and_then(|img| cover_url(base_url, img)),
        ..SManga::default()
    }))
}

fn parse_manga_list(doc: &Html, base: &Url, base_url: &str) -> Result<MangasPage, SourceError> {
    let card_sel = parse_selector(".comic-list .comic-item")?;
    let next_sel = parse_selector("ul.pager li.next:not(.disabled)")?;
    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        if let Some(manga) = manga_from_element(card, base, base_url)? {
            mangas.push(manga);
        }
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

fn parse_date(text: &str) -> i64 {
    let mut parts = text.trim().split('/');
    let (Some(day), Some(month), Some(year)) = (parts.next(), parts.next(), parts.next()) else {
        return 0;
    };
    let (Ok(day), Ok(month), Ok(year)) = (
        day.trim().parse::<u32>(),
        month.trim().parse::<u32>(),
        year.trim().parse::<i32>(),
    ) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(VIETNAM_OFFSET_SECONDS) else {
        return 0;
    };
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|datetime| offset.from_local_datetime(&datetime).single())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn strong_following_span(
    scope: ElementRef<'_>,
    needle: &str,
) -> Result<Option<String>, SourceError> {
    let strong_sel = parse_selector("strong")?;
    for strong in scope.select(&strong_sel) {
        if jsoup_text(strong).contains(needle)
            && let Some(span) = strong.next_sibling_element()
            && span.value().name() == "span"
        {
            return Ok(Some(jsoup_text(span)));
        }
    }
    Ok(None)
}

fn parse_rating(info: ElementRef<'_>) -> Result<Option<ext_common::api::MangaRating>, SourceError> {
    Ok(info
        .select(&parse_selector("#vote-desc")?)
        .next()
        .and_then(|el| {
            let text = jsoup_text(el);
            let captures = RATING_RE.as_ref()?.captures(&text)?;
            let value: f64 = captures.get(1)?.as_str().parse().ok()?;
            let votes: i32 = captures.get(2)?.as_str().parse().ok()?;
            rating_from_scale(value, 10.0, Some(votes))
        }))
}

fn content_rating_from_genres(genres: &[String]) -> Option<ContentRating> {
    if ADULT_TAGS.iter().any(|tag| genres.iter().any(|g| g == tag)) {
        Some(ContentRating::Adults)
    } else if genres.iter().any(|g| g == "16+") {
        Some(ContentRating::Mature)
    } else if genres.iter().any(|g| g == "15+") {
        Some(ContentRating::Teen)
    } else {
        None
    }
}

fn parse_details(doc: &Html, url: &str, base_url: &str) -> Result<SManga, SourceError> {
    let info = doc
        .select(&parse_selector(".comic-info")?)
        .next()
        .ok_or_else(|| SourceError::Other("comic-info not found".to_owned()))?;
    let title = doc
        .select(&parse_selector(".info-title")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("info-title not found".to_owned()))?;
    let genres: Vec<String> = info
        .select(&parse_selector(".tags a")?)
        .map(jsoup_text)
        .collect();
    let alt_titles = strong_following_span(info, "Tên khác")?.map_or_default(|raw| {
        raw.split(';')
            .map(|part| {
                let trimmed = part.trim();
                trimmed
                    .strip_prefix('(')
                    .and_then(|s| s.strip_suffix(')'))
                    .unwrap_or(trimmed)
                    .to_owned()
            })
            .filter(|part| !is_placeholder(part))
            .collect()
    });
    let authors: Vec<String> = info
        .select(&parse_selector("a[href*='/tac-gia/']")?)
        .map(jsoup_text)
        .filter(|text| !is_placeholder(text))
        .collect();
    let publication_status = match info
        .select(&parse_selector(".comic-stt")?)
        .next()
        .map(jsoup_text)
        .as_deref()
    {
        Some("Đang tiến hành") => 1,
        Some("Đã hoàn thành") => 2,
        _ => 0,
    };
    let groups: Vec<String> = info
        .select(&parse_selector("a[href*='/nhom-dich/']")?)
        .map(jsoup_text)
        .filter(|text| !is_placeholder(text))
        .collect();
    let extra_info = if groups.is_empty() {
        Vec::new()
    } else {
        vec![ExtraInfo {
            label: "Nhóm dịch".to_owned(),
            value: groups.join(", "),
        }]
    };
    let stats = MangaStats {
        views: strong_following_span(info, "Tổng lượt đọc")?
            .as_deref()
            .and_then(parse_count),
        likes: None,
        followers: doc
            .select(&parse_selector(".follow-number")?)
            .next()
            .and_then(|el| parse_count(&jsoup_text(el))),
    };
    let thumbnail_url = doc
        .select(&parse_selector(".comic-intro img.img-thumbnail")?)
        .next()
        .and_then(|img| cover_url(base_url, img));

    Ok(SManga {
        url: url.to_owned(),
        title: Some(title),
        alt_titles,
        thumbnail_url,
        author: (!authors.is_empty()).then(|| authors.join(", ")),
        description: None,
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        original_language: genres
            .iter()
            .find_map(|g| comic_type_language(g))
            .map(str::to_owned),
        content_rating: content_rating_from_genres(&genres),
        genres,
        status: publication_status,
        rating: parse_rating(info)?,
        extra_info,
        stats,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let row_sel = parse_selector("tr")?;
    let link_sel = parse_selector("a.text-capitalize")?;
    let span_sel = parse_selector("span")?;
    let td_sel = parse_selector("td")?;
    let mut chapters = Vec::new();
    for row in doc.select(&row_sel) {
        let Some(link) = row.select(&link_sel).next() else {
            continue;
        };
        let Some(span) = link.select(&span_sel).next() else {
            continue;
        };
        let raw_name = jsoup_text(span);
        let name = raw_name
            .rsplit_once("\u{2013} ")
            .map_or(raw_name.as_str(), |(_, tail)| tail)
            .replace("Chap Chap", "Chap");
        let href = abs_url(base, link, "href");
        let url = Url::parse(&href).map_or(href, |u| u.path().to_owned());
        let date_upload = row
            .select(&td_sel)
            .last()
            .map(jsoup_text)
            .map_or(0, |text| parse_date(&text));
        chapters.push(SChapter {
            url,
            name,
            chapter_number: -1.0,
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn build_filters(genres: Option<&[(String, String)]>) -> Vec<Filter> {
    let mut out = vec![
        Filter::Header {
            name: "Tìm theo tên sẽ bỏ qua các bộ lọc".to_owned(),
        },
        Filter::Header {
            name: "Chọn thể loại sẽ bỏ qua danh sách".to_owned(),
        },
    ];
    if let Some(items) = genres {
        let mut values = vec!["Tất cả".to_owned()];
        values.extend(items.iter().map(|(name, _)| name.clone()));
        out.push(Filter::Select {
            name: "Thể loại".to_owned(),
            values,
            default: 0,
        });
    }
    out.push(Filter::Select {
        name: "Danh sách".to_owned(),
        values: LIST_OPTIONS
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    });
    out
}

#[async_trait]
impl Source for TeleTruyen {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(cached) = self.cached_genres() {
            return Ok(build_filters(Some(&cached)));
        }
        if let Ok((doc, _)) = self.get_doc(format!("{}/the-loai", self.base_url())).await
            && let (Ok(link_sel), Ok(span_sel), Ok(small_sel)) = (
                parse_selector("li a"),
                parse_selector("span"),
                parse_selector("small"),
            )
        {
            let mut items = Vec::new();
            for link in doc.select(&link_sel) {
                if link.select(&small_sel).next().is_some()
                    && let Some(span) = link.select(&span_sel).next()
                    && let Some(href) = link.attr("href")
                {
                    let slug = href.rsplit('/').next().unwrap_or_default().to_owned();
                    items.push((jsoup_text(span), slug));
                }
            }
            if !items.is_empty() {
                *self
                    .genres
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(items.clone());
                return Ok(build_filters(Some(&items)));
            }
        }
        Ok(build_filters(None))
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
        self.fetch_manga_list("danh-sach/xem-nhieu", page, None)
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_manga_list("danh-sach/truyen-moi-cap-nhat", page, None)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            return self
                .fetch_manga_list("tim-kiem-nang-cao", page, Some(trimmed))
                .await;
        }
        let genres = self.cached_genres();
        let path = if let Some(items) = genres.as_deref() {
            let genre_idx = filters
                .iter()
                .find(|c| c.position == 2)
                .and_then(|c| c.select_state)
                .and_then(|s| usize::try_from(s).ok())
                .unwrap_or(0);
            if genre_idx > 0
                && let Some((_, slug)) = items.get(genre_idx - 1)
            {
                format!("the-loai/{slug}")
            } else {
                let list_idx = filters
                    .iter()
                    .find(|c| c.position == 3)
                    .and_then(|c| c.select_state)
                    .and_then(|s| usize::try_from(s).ok())
                    .unwrap_or(0);
                LIST_OPTIONS
                    .get(list_idx)
                    .map_or("danh-sach/xem-nhieu", |(_, p)| *p)
                    .to_owned()
            }
        } else {
            let list_idx = filters
                .iter()
                .find(|c| c.position == 2)
                .and_then(|c| c.select_state)
                .and_then(|s| usize::try_from(s).ok())
                .unwrap_or(0);
            LIST_OPTIONS
                .get(list_idx)
                .map_or("danh-sach/xem-nhieu", |(_, p)| *p)
                .to_owned()
        };
        self.fetch_manga_list(&path, page, None).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let base_url = self.base_url();
        let url = format!("{base_url}{}", manga.url);
        let (doc, base) = self.get_doc(url).await?;
        let details = parse_details(&doc, &manga.url, &base_url)?;
        let chapters = parse_chapters(&doc, &base)?;
        let related_sel = parse_selector(".comic-item")?;
        let mut related = Vec::new();
        for card in doc.select(&related_sel) {
            if let Some(item) = manga_from_element(card, &base, &base_url)? {
                related.push(item);
            }
        }
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: (!related.is_empty()).then_some(related),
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
        let url = format!("{}{}", self.base_url(), chapter.url);
        let (doc, base) = self.get_doc(url).await?;
        let image_selector = parse_selector("img[data-chapter-page]")?;
        Ok(doc
            .select(&image_selector)
            .enumerate()
            .map(|(index, image)| {
                let attr = if image.attr("data-src").is_some() {
                    "data-src"
                } else {
                    "src"
                };
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(abs_url(&base, image, attr)),
                    music_key: None,
                }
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
        let raw = self.image_url(page).await?;
        let response = self.net.send(Request::get(&raw)).await?;
        let response = if !(200..300).contains(&response.code)
            && let Ok(mut parsed) = Url::parse(&raw)
            && parsed
                .host_str()
                .is_some_and(|host| OLD_IMAGE_HOSTS.contains(&host))
            && parsed.set_host(Some("imgx.online")).is_ok()
        {
            self.net.send(Request::get(parsed)).await?.success()?
        } else {
            response.success()?
        };
        let fetched = response.into_fetched();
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
    fn parses_vietnam_dates() {
        assert_eq!(parse_date("23/12/2025"), 1_766_422_800_000);
        assert_eq!(parse_date("invalid"), 0);
    }

    #[test]
    fn parses_counts() {
        assert_eq!(parse_count("12,345"), Some(12_345));
        assert_eq!(parse_count("2.5K"), Some(2_500));
    }
}
