#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{NaiveDate, NaiveTime};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.darthsanddroids.net";
const SOURCE_ID: i64 = 1_395_072_850_055_110_585;
const HOST_OFFSET_SECS: i32 = 7 * 3600;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;

const DESCRIPTION: &str = "What if Star Wars as we know it didn't exist, but instead the\n\
plot of the movies was being made up on the spot by players of\n\
a Tabletop Game?\n\n\
Well, for one, the results might actually make a lot more sense,\n\
from an out-of-story point of view…";

const THUMBNAILS: &[&str] = &[
    "/cast/QuiGon.jpg",
    "/cast/Anakin2.jpg",
    "/cast/ObiWan3.jpg",
    "/cast/JarJar2.jpg",
    "/cast/Leia4.jpg",
    "/cast/Han5.jpg",
    "/cast/Luke6.jpg",
    "/cast/Cassian.jpg",
    "/cast/C3PO4.jpg",
    "/cast/Finn7.jpg",
    "/cast/Han4.jpg",
    "/cast/Hux8.jpg",
];

static PAGE_DATE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"Published:\s+(\w+,\s+\d+\s+\w+,\s+\d+;\s+\d+:\d+:\d+\s+\w+)").ok()
});

pub struct DarthsDroids {
    info: SourceInfo,
    net: Net,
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

fn attr_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => {
            base.join(value).map_or_else(|_| String::new(), Into::into)
        }
        _ => String::new(),
    }
}

fn without_domain(raw: &str) -> String {
    let Ok(parsed) = Url::parse(raw) else {
        return raw.to_owned();
    };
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
}

fn local_millis(day: NaiveDate, time: NaiveTime, offset_secs: i32) -> i64 {
    day.and_time(time)
        .and_utc()
        .timestamp_millis()
        .saturating_sub(i64::from(offset_secs) * 1000)
}

fn date_millis(day: NaiveDate) -> i64 {
    local_millis(day, NaiveTime::MIN, HOST_OFFSET_SECS)
}

fn parse_day(text: &str) -> i64 {
    NaiveDate::parse_from_str(text, "%a %e %b, %Y").map_or(0, date_millis)
}

fn parse_page_date(text: &str) -> i64 {
    let (day, rest) = text.split_once(';').map_or((text, ""), |(d, r)| (d, r));
    let Ok(date) = NaiveDate::parse_from_str(day, "%A, %e %B, %Y") else {
        return 0;
    };
    let (time, zone) = rest
        .trim_end_matches('.')
        .rsplit_once(' ')
        .map_or((rest, ""), |(t, z)| (t, z));
    let Ok(time) = NaiveTime::parse_from_str(time.trim(), "%H:%M:%S") else {
        return 0;
    };
    let offset = match zone {
        "UTC" | "GMT" | "UT" | "Z" => 0,
        "PDT" | "MST" => -7 * 3600,
        "PST" => -8 * 3600,
        "MDT" | "CST" => -6 * 3600,
        "CDT" | "EST" => -5 * 3600,
        "EDT" => -4 * 3600,
        _ => HOST_OFFSET_SECS,
    };
    local_millis(date, time, offset)
}

fn series(url: &str, title: &str, status: i32, nth: usize) -> SManga {
    let thumbnail = THUMBNAILS.get(nth).map_or("/cast/Vader4.jpg", |path| path);
    SManga {
        url: without_domain(url),
        title: Some(title.to_owned()),
        thumbnail_url: Some(format!("{BASE_URL}{thumbnail}")),
        author: Some("David Morgan-Mar & Co.".to_owned()),
        artist: Some("David Morgan-Mar & Co.".to_owned()),
        description: Some(DESCRIPTION.to_owned()),
        genre: Some("Campaign Comic, Comedy, Space Opera, Science Fiction".to_owned()),
        status,
        update_strategy: if status == COMPLETED {
            UpdateStrategy::OnlyFetchOnce
        } else {
            UpdateStrategy::AlwaysUpdate
        },
        initialized: true,
        ..SManga::default()
    }
}

impl DarthsDroids {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Darths & Droids".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Darths & Droids ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((doc, base))
    }

    async fn popular_list(&self) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/archive.html")).await?;
        let rows = selector("div.text > table.text > tbody > tr")?;
        let headings = selector("th")?;
        let archives = selector("td[colspan=\"3\"] > a")?;
        let mut mangas = Vec::new();
        let mut next_title = self.info.name.clone();
        let mut nth = 0;
        for row in doc.select(&rows) {
            if let Some(heading) = row.select(&headings).next() {
                next_title = format!("{} {}", self.info.name, jsoup_text(heading));
            } else if let Some(archive) = row.select(&archives).next() {
                mangas.push(series(
                    &attr_url(&base, archive, "href"),
                    &next_title,
                    COMPLETED,
                    nth,
                ));
                nth += 1;
            } else {
                mangas.push(series(
                    &format!("{BASE_URL}/archive.html"),
                    &next_title,
                    ONGOING,
                    nth,
                ));
                break;
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        self.popular_list()
            .await?
            .mangas
            .into_iter()
            .find(|found| found.title == manga.title)
            .ok_or_else(|| SourceError::Other("no series with that title".to_owned()))
    }

    async fn chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        let page_date = doc
            .select(&selector("br + i")?)
            .filter_map(|element| {
                PAGE_DATE_RE
                    .as_ref()?
                    .captures(&jsoup_text(element))?
                    .get(1)
                    .map(|found| found.as_str().to_owned())
            })
            .map(|text| parse_page_date(&text))
            .next()
            .unwrap_or(0);
        let rows = selector("div.text > table.text > tbody > tr")?;
        let cells = selector("td")?;
        let anchors = selector("a")?;
        let mut chapters = Vec::new();
        let mut number = 0.0_f32;
        for row in doc.select(&rows) {
            let cell_list: Vec<ElementRef<'_>> = row.select(&cells).collect();
            if let Some(anchor) = cell_list
                .get(2)
                .and_then(|cell| cell.select(&anchors).next())
            {
                let date = cell_list
                    .first()
                    .map_or_else(String::new, |cell| jsoup_text(*cell));
                chapters.push(SChapter {
                    url: without_domain(&attr_url(&base, anchor, "href")),
                    name: jsoup_text(anchor),
                    chapter_number: number,
                    date_upload: parse_day(&date),
                    ..SChapter::default()
                });
                number += 1.0;
            } else if !cell_list.iter().any(|cell| cell.attr("colspan").is_some())
                && let Some(anchor) = cell_list
                    .first()
                    .and_then(|cell| cell.select(&anchors).next())
            {
                chapters.push(SChapter {
                    url: without_domain(&attr_url(&base, anchor, "href")),
                    name: jsoup_text(anchor),
                    chapter_number: number,
                    date_upload: page_date,
                    ..SChapter::default()
                });
                number += 1.0;
            }
        }
        chapters.reverse();
        Ok(chapters)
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
impl Source for DarthsDroids {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.popular_list().await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        _query: &str,
        _changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga = if fetch_details {
            self.manga_details(&manga).await?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.chapter_list(&manga).await?
        } else {
            chapters
        };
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
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        Ok(doc
            .select(&selector("div.center img")?)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(attr_url(&base, image, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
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
    fn parses_the_archive_date_column_at_the_host_offset() {
        assert_eq!(parse_day("Fri 14 Sep, 2007"), 1_189_702_800_000);
        assert_eq!(parse_day("Tue 20 Jan, 2009"), 1_232_384_400_000);
        assert_eq!(parse_day("not a date"), 0);
    }

    #[test]
    fn parses_the_archive_footer_date() {
        assert_eq!(
            parse_page_date("Sunday, 26 May, 2024; 03:08:46 PDT"),
            1_716_718_126_000
        );
        assert_eq!(
            parse_page_date("Monday, 21 January, 2008; 00:00:00 UTC"),
            1_200_873_600_000
        );
        assert_eq!(parse_page_date("garbage"), 0);
    }

    #[test]
    fn strips_the_domain_from_archive_urls() {
        assert_eq!(
            without_domain("https://www.darthsanddroids.net/archive1.html"),
            "/archive1.html"
        );
    }

    #[test]
    fn picks_a_distinct_thumbnail_per_book() {
        assert_eq!(
            series("/archive1.html", "t", COMPLETED, 0)
                .thumbnail_url
                .as_deref(),
            Some("https://www.darthsanddroids.net/cast/QuiGon.jpg")
        );
        assert_eq!(
            series("/archive1.html", "t", COMPLETED, 11)
                .thumbnail_url
                .as_deref(),
            Some("https://www.darthsanddroids.net/cast/Hux8.jpg")
        );
        assert_eq!(
            series("/archive.html", "t", ONGOING, 12)
                .thumbnail_url
                .as_deref(),
            Some("https://www.darthsanddroids.net/cast/Vader4.jpg")
        );
    }

    #[test]
    fn books_are_fetched_once_when_finished() {
        assert_eq!(
            series("/archive1.html", "t", COMPLETED, 0).update_strategy,
            UpdateStrategy::OnlyFetchOnce
        );
        assert_eq!(
            series("/archive.html", "t", ONGOING, 0).update_strategy,
            UpdateStrategy::AlwaysUpdate
        );
    }
}
