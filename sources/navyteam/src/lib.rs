mod html;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Mutex;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector, strip_domain};

pub type Clock = std::sync::Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://navyteams.com";
const SOURCE_ID: i64 = 2_905_603_390_871_515_946;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const PREF_OVERRIDE_BASE_URL: &str = "overrideBaseUrl";
const PREF_TITLE: &str = "Tên miền tự chọn";
const PREF_DIALOG_MESSAGE: &str = "Bỏ trống để sử dụng giá trị mặc định";
const SITE_OFFSET_SECONDS: i32 = 7 * 3600;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Deserialize)]
struct SearchResult {
    slug: String,
    title: String,
    cover: String,
}

pub struct NavyTeam {
    info: SourceInfo,
    net: Net,
    now: Clock,
    base_url: Mutex<String>,
}

impl NavyTeam {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "NavyTeam".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("NavyTeam ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            base_url: Mutex::new(BASE_URL.to_owned()),
        }
    }

    fn base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| BASE_URL.to_owned(), |guard| guard.clone())
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.base_url(), chapter.url)
    }

    fn now_ms(&self) -> i64 {
        (self.now)()
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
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

    fn preferences(&self) -> Vec<Preference> {
        let current = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some(PREF_OVERRIDE_BASE_URL.to_owned()),
            title: Some(PREF_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(BASE_URL.to_owned()),
            dialog_title: Some(PREF_TITLE.to_owned()),
            dialog_message: Some(PREF_DIALOG_MESSAGE.to_owned()),
            text: None,
        }]
    }
}

fn parse_popular(doc: &Html, base: &Url, page: i32) -> Result<MangasPage, SourceError> {
    let anchor_sel = parse_selector("a[href*='/truyen/']")?;
    let title_sel = parse_selector(".comic-title")?;
    let cover_sel = parse_selector(".comic-cover img")?;
    let mut mangas = Vec::new();
    for card in doc.select(&parse_selector(".comic-item")?) {
        let Some(link) = card.select(&anchor_sel).next() else {
            continue;
        };
        let Some(title) = card
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .filter(|text| !text.trim().is_empty())
        else {
            continue;
        };
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(title),
            thumbnail_url: card
                .select(&cover_sel)
                .next()
                .map(|image| abs_url(base, image, "src")),
            ..SManga::default()
        });
    }
    let next_page = (page + 1).to_string();
    let has_next_page = doc
        .select(&parse_selector(".pagination a, nav a")?)
        .any(|link| page_parameter(&abs_url(base, link, "href")).as_deref() == Some(&next_page));
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn page_parameter(url: &str) -> Option<String> {
    Url::parse(url)
        .ok()?
        .query_pairs()
        .find(|(key, _)| key == "page")
        .map(|(_, value)| value.into_owned())
}

fn find_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    for row in doc.select(&parse_selector(".info-row")?) {
        let is_match = row
            .select(&parse_selector(".info-label")?)
            .next()
            .is_some_and(|element| jsoup_text(element) == label);
        if !is_match {
            continue;
        }
        return Ok(row
            .select(&parse_selector(".info-value")?)
            .next()
            .map(jsoup_text)
            .filter(|text| !text.trim().is_empty()));
    }
    Ok(None)
}

fn parse_details(doc: &Html, base: &Url, manga_url: &str) -> Result<SManga, SourceError> {
    let title = doc
        .select(&parse_selector(".info-title h2")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let thumbnail_url = doc
        .select(&parse_selector(".info-cover img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    let author = find_value(doc, "Tác giả")?;
    let genre = match doc.select(&parse_selector(".tags")?).next() {
        Some(tags) => genre_links(tags)?
            .into_iter()
            .map(|text| text.strip_prefix('#').unwrap_or(&text).trim().to_owned())
            .filter(|text| !text.is_empty())
            .fold(Vec::new(), |mut unique: Vec<String>, text| {
                if !unique.contains(&text) {
                    unique.push(text);
                }
                unique
            })
            .join(", "),
        None => String::new(),
    };
    let genre = if genre.is_empty() { None } else { Some(genre) };
    let description = doc
        .select(&parse_selector(
            ".pop-description, .description, .story-description",
        )?)
        .next()
        .map(jsoup_text);
    let status = match find_value(doc, "Tình trạng")?
        .map(|value| value.to_lowercase())
        .as_deref()
    {
        Some("ongoing") => ONGOING,
        Some("completed") => COMPLETED,
        _ => 0,
    };
    let genres: Vec<String> = genre
        .as_deref()
        .map_or_else(Vec::new, |s| s.split(", ").map(str::to_owned).collect());
    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(title),
        thumbnail_url,
        author,
        original_language: genres
            .iter()
            .find_map(|s| ext_common::metadata::comic_type_language(s))
            .map(str::to_owned),
        content_rating: genres
            .iter()
            .any(|s| matches!(s.as_str(), "18+" | "Adult" | "Smut" | "Hentai" | "NSFW"))
            .then_some(ext_common::api::ContentRating::Adults),
        genres,
        extra_info: [("Nhóm dịch", Some(scanlators(doc)?.join(", ")))]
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
        stats: ext_common::api::MangaStats {
            views: find_value(doc, "Lượt xem")?
                .as_deref()
                .and_then(parse_count),
            ..Default::default()
        },
        genre: None,
        description,
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        ..SManga::default()
    })
}

fn genre_links(tags: ElementRef<'_>) -> Result<Vec<String>, SourceError> {
    Ok(tags
        .select(&parse_selector("a[href*='/the-loai/']")?)
        .map(jsoup_text)
        .collect())
}

fn parse_chapters(doc: &Html, base: &Url, now: i64) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = parse_selector(".episode-title a[href*='/truyen/'][href*='/chap-']")?;
    let name_sel = parse_selector("h3")?;
    let date_sel = parse_selector(".chapter-date")?;
    let mut chapters = Vec::new();
    let teams = scanlators(doc)?;
    for link in doc.select(&link_sel) {
        let name = link
            .select(&name_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let date = link.select(&date_sel).next().map(jsoup_text);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            scanlators: teams.clone(),
            chapter_number: -1.0,
            date_upload: parse_chapter_date(date.as_deref(), now),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn first_number(text: &str) -> Option<i64> {
    let start = text.find(|ch: char| ch.is_ascii_digit())?;
    let digits: String = text[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

fn chapter_duration_ms(normalized: &str) -> Option<i64> {
    let unit = if normalized.contains("giây") {
        1_000
    } else if normalized.contains("phút") {
        60 * 1_000
    } else if normalized.contains("giờ") {
        60 * 60 * 1_000
    } else if normalized.contains("tuần") {
        7 * DAY_MS
    } else if normalized.contains("tháng") {
        30 * DAY_MS
    } else if normalized.contains("năm") {
        365 * DAY_MS
    } else if normalized.contains("ngày") {
        DAY_MS
    } else {
        return None;
    };
    Some(unit)
}

fn parse_chapter_date(date: Option<&str>, now: i64) -> i64 {
    let Some(date) = date else {
        return 0;
    };
    let trimmed = date.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let normalized = trimmed.to_lowercase();
    if normalized.contains("hôm nay") || normalized.contains("vừa") {
        return now;
    }
    if normalized.contains("hôm qua") {
        return now - DAY_MS;
    }
    let Some(number) = first_number(&normalized) else {
        return parse_day_month_year(trimmed);
    };
    chapter_duration_ms(&normalized)
        .map_or_else(|| parse_day_month_year(trimmed), |unit| now - number * unit)
}

fn parse_day_month_year(date: &str) -> i64 {
    let Ok(parsed) = NaiveDate::parse_from_str(date, "%d/%m/%Y") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(SITE_OFFSET_SECONDS) else {
        return 0;
    };
    parsed
        .and_hms_opt(0, 0, 0)
        .and_then(|time| offset.from_local_datetime(&time).single())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

#[async_trait]
impl Source for NavyTeam {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.base_url.lock()
        {
            *guard = if text.trim().is_empty() {
                BASE_URL.to_owned()
            } else {
                text
            };
        }
        Ok(self.preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!(
            "{}/danh-sach-truyen/truyen-tranh",
            self.base_url()
        ))
        .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        url.query_pairs_mut().append_pair("page", &page.to_string());
        let (doc, base) = self.get_doc(url.as_str()).await?;
        parse_popular(&doc, &base, page)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: Vec::new(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim()) {
            let base_url = self.base_url();
            let mut segments = url.path_segments().into_iter().flatten();
            let mut mangas = Vec::new();
            if url.host_str()
                == Url::parse(&base_url)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_owned))
                    .as_deref()
                && segments.next() == Some("truyen")
                && let Some(slug) = segments.next().filter(|s| !s.trim().is_empty())
            {
                let path = format!("/truyen/{slug}");
                let (doc, base) = self.get_doc(&format!("{base_url}{path}")).await?;
                mangas.push(parse_details(&doc, &base, &path)?);
            }
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        if page > 1 || query.trim().is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let mut url = Url::parse(&format!("{}/api/search-story", self.base_url()))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        url.query_pairs_mut().append_pair("keyword", query);
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let results: Vec<SearchResult> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(MangasPage {
            mangas: results
                .into_iter()
                .map(|result| SManga {
                    url: format!("/truyen/{}", result.slug),
                    title: Some(result.title),
                    thumbnail_url: Some(result.cover),
                    update_strategy: UpdateStrategy::AlwaysUpdate,
                    ..SManga::default()
                })
                .collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&self.manga_url(&manga)).await?;
        let now = self.now_ms();
        Ok(MangaUpdate {
            manga: parse_details(&doc, &base, &manga.url)?,
            chapters: parse_chapters(&doc, &base, now)?,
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
        let (doc, base) = self.get_doc(&self.chapter_url(chapter)).await?;
        Ok(doc
            .select(&parse_selector("img.manga-img")?)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = &text[start..];
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
        .unwrap_or(raw.len());
    let (digits, suffix) = raw.split_at(end);
    let suffix = suffix
        .trim_start()
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .next()?;
    let scale = match suffix.to_ascii_uppercase().as_str() {
        "K" => 1000.0,
        "M" => 1_000_000.0,
        "B" => 1_000_000_000.0,
        _ => return digits.replace([',', '.'], "").parse().ok(),
    };
    let value = digits.replace(',', ".").parse::<f64>().ok()? * scale;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "Round a scaled site count to the nearest integer"
    )]
    Some(value.round() as i64)
}

fn scanlators(doc: &Html) -> Result<Vec<String>, SourceError> {
    let raw = find_value(doc, "Nhóm dịch")?.unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    Ok(raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty() && seen.insert(*s))
        .map(str::to_owned)
        .collect())
}
#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    #[test]
    fn relative_dates_are_measured_back_from_now() {
        assert_eq!(
            parse_chapter_date(Some("1 giờ trước"), NOW),
            NOW - 3_600_000
        );
        assert_eq!(
            parse_chapter_date(Some("2 ngày trước"), NOW),
            NOW - 2 * DAY_MS
        );
        assert_eq!(
            parse_chapter_date(Some("1 tuần trước"), NOW),
            NOW - 7 * DAY_MS
        );
        assert_eq!(parse_chapter_date(Some("hôm qua"), NOW), NOW - DAY_MS);
        assert_eq!(parse_chapter_date(Some("hôm nay"), NOW), NOW);
    }

    #[test]
    fn absolute_dates_use_the_site_timezone() {
        assert_eq!(
            parse_chapter_date(Some("06/12/2026"), NOW),
            1_796_490_000_000
        );
        assert_eq!(parse_chapter_date(Some("00-00-0000"), NOW), 0);
        assert_eq!(parse_chapter_date(Some(""), NOW), 0);
        assert_eq!(parse_chapter_date(None, NOW), 0);
    }

    #[test]
    fn page_parameters_are_read_from_links() {
        assert_eq!(
            page_parameter("https://navyteams.com/truyen?page=2").as_deref(),
            Some("2")
        );
        assert_eq!(page_parameter("https://navyteams.com/truyen"), None);
    }
}
