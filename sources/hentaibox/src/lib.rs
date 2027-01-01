mod html;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::LazyLock;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, own_text, parse_selector};

pub type Clock = std::sync::Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaibox.top";
const SOURCE_ID: i64 = 3_202_486_731_583_021_190;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const UNKNOWN_AUTHOR: &str = "Đang cập nhật";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const DATE_FORMAT: &str = "%d/%m/%Y";
const SITE_OFFSET_SECONDS: i32 = 7 * 3600;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

const SORT_OPTIONS: &[(&str, Option<&str>)] = &[
    ("Mới cập nhật", None),
    ("Truyện mới", Some("created")),
    ("Xem nhiều", Some("views")),
    ("A → Z", Some("az")),
];

const STATUS_OPTIONS: &[(&str, Option<&str>)] =
    &[("Tất cả", None), ("Hoàn thành", Some("completed"))];

static RELATIVE_DATE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d+)\s*(giây|phút|giờ|ngày|tuần|tháng|năm)").ok());

pub struct HentaiBox {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl HentaiBox {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "HentaiBox".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("HentaiBox ({})", lang.to_uppercase()),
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

    async fn get_manga_list(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url.as_str()).await?;
        let mut mangas = Vec::new();
        for card in doc.select(&parse_selector(".cards .card")?) {
            mangas.push(card_to_smanga(card, &base)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc
                .select(&parse_selector(".pager a[rel=next]")?)
                .next()
                .is_some(),
        })
    }

    fn list_url(
        page: i32,
        genre: Option<&str>,
        sort: Option<&str>,
        status: Option<&str>,
    ) -> Result<Url, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
            if let Some(genre) = genre {
                segments.extend(["the-loai", genre]);
            } else {
                segments.push("danh-sach");
            }
        }
        let mut pairs: Vec<(&str, String)> = Vec::new();
        if let Some(sort) = sort {
            pairs.push(("sort", sort.to_owned()));
        }
        if let Some(status) = status {
            pairs.push(("status", status.to_owned()));
        }
        if page > 1 {
            pairs.push(("page", page.to_string()));
        }
        if !pairs.is_empty() {
            let mut query = url.query_pairs_mut();
            for (key, value) in &pairs {
                query.append_pair(key, value);
            }
        }
        Ok(url)
    }
}

fn strip_domain(url: &str) -> String {
    url.strip_prefix(BASE_URL).unwrap_or(url).to_owned()
}

fn card_to_smanga(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link = card
        .select(&parse_selector(".card-body h3 a")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing card link".to_owned()))?;
    Ok(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(jsoup_text(link)),
        thumbnail_url: card
            .select(&parse_selector(".card-img img")?)
            .next()
            .map(|image| abs_url(base, image, "src")),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    })
}

fn fact(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let needle = label.to_lowercase();
    for item in doc.select(&parse_selector(".detail-head .facts li")?) {
        let matches = item
            .select(&parse_selector("span")?)
            .any(|span| own_text(span).to_lowercase().contains(&needle));
        if !matches {
            continue;
        }
        return Ok(item
            .select(&parse_selector("b")?)
            .next()
            .map(jsoup_text)
            .filter(|value| !value.is_empty()));
    }
    Ok(None)
}

fn parse_details(doc: &Html, base: &Url, manga_url: &str) -> Result<SManga, SourceError> {
    let title = doc
        .select(&parse_selector(".detail-head h1")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let thumbnail_url = doc
        .select(&parse_selector(".detail-cover img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    let author = fact(doc, "Tác giả")?.filter(|author| author != UNKNOWN_AUTHOR);
    let genre = {
        let chips: Vec<String> = doc
            .select(&parse_selector(".detail-head a.chip")?)
            .map(jsoup_text)
            .collect();
        if chips.is_empty() {
            None
        } else {
            Some(chips.join(", "))
        }
    };
    let status = match doc
        .select(&parse_selector(".detail-head .pill")?)
        .next()
        .map(|pill| jsoup_text(pill).to_lowercase())
        .as_deref()
    {
        Some("đang tiến hành") => ONGOING,
        Some("hoàn thành") => COMPLETED,
        _ => 0,
    };
    let description = doc
        .select(&parse_selector(".detail-body .desc")?)
        .next()
        .map(jsoup_text);
    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(title),
        thumbnail_url,
        author,
        genre,
        description,
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        ..SManga::default()
    })
}

fn duration_ms(unit: &str) -> i64 {
    match unit {
        "giây" => 1_000,
        "phút" => 60 * 1_000,
        "giờ" => 60 * 60 * 1_000,
        "ngày" => DAY_MS,
        "tuần" => 7 * DAY_MS,
        "tháng" => 30 * DAY_MS,
        _ => 365 * DAY_MS,
    }
}

fn parse_date(text: Option<&str>, now: i64) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    if let Some(regex) = RELATIVE_DATE.as_ref()
        && let Some(captures) = regex.captures(text)
    {
        let amount = captures
            .get(1)
            .and_then(|value| value.as_str().parse::<i64>().ok())
            .unwrap_or(0);
        let unit = captures.get(2).map_or("", |value| value.as_str());
        return now - duration_ms(unit) * amount;
    }
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), DATE_FORMAT) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(SITE_OFFSET_SECONDS) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|time| offset.from_local_datetime(&time).single())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn parse_chapters(doc: &Html, base: &Url, now: i64) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for item in doc.select(&parse_selector("ul.chapters li[data-n]")?) {
        let link = item
            .select(&parse_selector("a")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let name = link
            .select(&parse_selector(".ch-name")?)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let date = link
            .select(&parse_selector(".ch-meta")?)
            .next()
            .map(|meta| own_text(meta));
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            chapter_number: item
                .attr("data-n")
                .and_then(|number| number.parse::<f32>().ok())
                .unwrap_or(-1.0),
            date_upload: parse_date(date.as_deref(), now),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Filters are ignored when searching by name".to_owned(),
        },
        Filter::Select {
            name: "Sắp xếp".to_owned(),
            values: SORT_OPTIONS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "Tình trạng".to_owned(),
            values: STATUS_OPTIONS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Header {
            name: "Status only applies without a genre".to_owned(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_HINT.to_owned(),
        },
    ]
}

fn select_value<'a>(
    changes: &[FilterChange],
    position: i32,
    options: &'a [(&str, Option<&str>)],
) -> Option<&'a str> {
    let change = changes.iter().find(|change| change.position == position)?;
    let index = usize::try_from(change.select_state?).ok()?;
    options.get(index).and_then(|(_, value)| *value)
}

#[async_trait]
impl Source for HentaiBox {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::list_url(page, None, Some("views"), None)?;
        self.get_manga_list(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::list_url(page, None, None, None)?;
        self.get_manga_list(&url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let mut url = Url::parse(&format!("{BASE_URL}/tim-kiem"))
                .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
            url.query_pairs_mut().append_pair("q", query.trim());
            if page > 1 {
                url.query_pairs_mut().append_pair("page", &page.to_string());
            }
            return self.get_manga_list(&url).await;
        }
        let sort = select_value(filters, 1, SORT_OPTIONS);
        let status = select_value(filters, 2, STATUS_OPTIONS);
        let url = Self::list_url(page, None, sort, status)?;
        self.get_manga_list(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let now = (self.now)();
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
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        Ok(doc
            .select(&parse_selector(".reader figure.page img")?)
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

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    #[test]
    fn relative_dates_are_measured_back_from_now() {
        assert_eq!(parse_date(Some("2 giờ trước"), NOW), NOW - 2 * 3_600_000);
        assert_eq!(parse_date(Some("3 tuần trước"), NOW), NOW - 21 * DAY_MS);
        assert_eq!(parse_date(Some("1 năm trước"), NOW), NOW - 365 * DAY_MS);
    }

    #[test]
    fn absolute_dates_use_the_site_timezone() {
        assert_eq!(parse_date(Some("15/10/2026"), NOW), 1_791_997_200_000);
        assert_eq!(parse_date(Some("junk"), NOW), 0);
        assert_eq!(parse_date(None, NOW), 0);
    }

    #[test]
    fn sort_option_values_match_the_query_strings() {
        let changes = [FilterChange {
            position: 1,
            select_state: Some(3),
            ..FilterChange::default()
        }];
        assert_eq!(select_value(&changes, 1, SORT_OPTIONS), Some("az"));
        assert_eq!(select_value(&[], 1, SORT_OPTIONS), None);
    }
}
