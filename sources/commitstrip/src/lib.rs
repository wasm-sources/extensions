#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{Datelike, Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Html, Selector};
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.commitstrip.com";
const LOGO_EN: &str = "https://i.imgur.com/HODJlt9.jpg";
const LOGO_FR: &str = "https://i.imgur.com/I7ps9zS.jpg";
const AUTHOR_EN: &str = "Mark Nightingale";
const AUTHOR_FR: &str = "Thomas Gx";
const ARTIST: &str = "Etienne Issartial";
const SUMMARY_EN: &str = "The blog relating the daily life of web agency developers.";
const SUMMARY_FR: &str = "Le blog qui raconte la vie des codeurs";
const NOTE: &str = "\n\nNote: This entry includes all the chapters published in";

static DATE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\d{4}/\d{2}/\d{2}").ok());
static PAGE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\d+").ok());

pub struct CommitStrip {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl CommitStrip {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let id = match lang {
            "fr" => 4_187_575_309_418_573_632,
            _ => 5_328_240_584_854_276_436,
        };
        Self {
            info: SourceInfo {
                id,
                name: "Commit Strip".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Commit Strip ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn current_year(&self) -> i32 {
        Local
            .timestamp_millis_opt((self.now)())
            .single()
            .map_or(2026, |date| date.year())
    }

    fn create_manga(&self, year: i32) -> SManga {
        let lang = &self.info.lang;
        let (thumbnail, author, summary) = match lang.as_str() {
            "fr" => (LOGO_FR, AUTHOR_FR, SUMMARY_FR),
            _ => (LOGO_EN, AUTHOR_EN, SUMMARY_EN),
        };
        SManga {
            url: format!("{BASE_URL}/{lang}/{year}"),
            title: Some(format!("Commit Strip ({year})")),
            thumbnail_url: Some(thumbnail.to_owned()),
            artist: Some(ARTIST.to_owned()),
            author: Some(author.to_owned()),
            description: Some(format!("{summary} {NOTE} {year}")),
            status: if year == self.current_year() { 1 } else { 2 },
            ..SManga::default()
        }
    }

    async fn fetch_document(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn fetch_chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{}/?", manga.url)))
            .await?;
        if response.code == 404 {
            return Ok(Vec::new());
        }
        let pages = {
            let document = Html::parse_document(&response.text());
            last_number(&document).unwrap_or(1)
        };
        let mut chapters = Vec::new();
        for page in 1..=pages {
            let doc = self
                .fetch_document(format!("{}/page/{page}/?", manga.url))
                .await?;
            let found = parse_chapters(&doc, BASE_URL, &self.info.lang);
            chapters.extend(found);
        }
        let mut seen = std::collections::HashSet::new();
        chapters.retain(|chapter| seen.insert(chapter.url.clone()));
        let total = i32::try_from(chapters.len()).unwrap_or(i32::MAX);
        for (index, chapter) in chapters.iter_mut().enumerate() {
            let position = i32::try_from(index).unwrap_or(i32::MAX);
            let number = u16::try_from(total - position).unwrap_or(u16::MAX);
            chapter.chapter_number = f32::from(number);
        }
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: scraper::ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &url::Url, element: scraper::ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn last_number(document: &Html) -> Option<i32> {
    let sel = selector(".wp-pagenavi .pages").ok()?;
    let text = document.select(&sel).next().map_or_else(
        || "1".to_owned(),
        |element| element.text().collect::<String>(),
    );
    let pattern = PAGE_RE.as_ref()?;
    pattern
        .find_iter(&text)
        .last()
        .and_then(|found| found.as_str().parse::<i32>().ok())
}

fn parse_chapters(document: &Html, base_url: &str, lang: &str) -> Vec<SChapter> {
    let Ok(link_sel) = selector(".excerpt a") else {
        return Vec::new();
    };
    let Ok(span_sel) = selector("span") else {
        return Vec::new();
    };
    let prefix = format!("{base_url}/{lang}");
    document
        .select(&link_sel)
        .map(|element| {
            let href = element.attr("href").unwrap_or_default();
            let url = format!("{prefix}{}", href.strip_prefix(base_url).unwrap_or(href));
            SChapter {
                url: url.clone(),
                name: element
                    .select(&span_sel)
                    .map(jsoup_text)
                    .collect::<Vec<_>>()
                    .join(" "),
                date_upload: parse_date(&url),
                ..SChapter::default()
            }
        })
        .collect()
}

fn parse_date(url: &str) -> i64 {
    let Some(pattern) = DATE_RE.as_ref() else {
        return 0;
    };
    let Some(found) = pattern.find(url).map(|found| found.as_str()) else {
        return 0;
    };
    NaiveDate::parse_from_str(found, "%Y/%m/%d")
        .ok()
        .and_then(|day| day.and_hms_opt(0, 0, 0))
        .and_then(|time| Local.from_local_datetime(&time).earliest())
        .map_or(0, |time| time.timestamp_millis())
}

#[async_trait]
impl Source for CommitStrip {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let current = self.current_year();
        let mangas = (2012..=current)
            .rev()
            .map(|year| self.create_manga(year))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let needle = query.to_lowercase();
        let current = self.current_year();
        let mangas = (2012..=current)
            .rev()
            .map(|year| self.create_manga(year))
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&needle)
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        manga.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let fetched = self.fetch_chapters(&manga).await?;
        Ok(MangaUpdate {
            manga,
            chapters: fetched,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{}/?", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(chapter.url.clone()))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let doc = self.fetch_document(chapter.url.clone()).await?;
        let base =
            url::Url::parse(&chapter.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let image = selector(".entry-content p img")
            .ok()
            .and_then(|sel| doc.select(&sel).next())
            .map_or_else(String::new, |element| abs_url(&base, element, "src"));
        Ok(vec![Page {
            index: 0,
            url: String::new(),
            image_url: Some(image),
            music_key: None,
        }])
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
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
    fn dates_are_taken_from_the_chapter_url_at_the_start_of_the_local_day() {
        assert_eq!(
            parse_date("https://www.commitstrip.com/en/2024/03/09/some-strip/"),
            Local
                .with_ymd_and_hms(2024, 3, 9, 0, 0, 0)
                .earliest()
                .map_or(0, |time| time.timestamp_millis())
        );
        assert_eq!(parse_date("https://www.commitstrip.com/en/"), 0);
        assert_eq!(parse_date("2024/13/09"), 0);
    }

    #[test]
    fn the_page_count_is_the_last_number_in_the_pager() {
        let doc = Html::parse_document(
            r#"<div class="wp-pagenavi"><span class="pages">Page 1 of 7</span></div>"#,
        );
        assert_eq!(last_number(&doc), Some(7));
        assert_eq!(last_number(&Html::parse_document("<p>none</p>")), Some(1));
    }

    #[test]
    fn chapter_urls_keep_the_site_prefix() {
        let doc = Html::parse_document(
            r#"<div class="excerpt"><a href="https://www.commitstrip.com/2024/03/09/strip/"><span>Strip</span></a></div>"#,
        );
        let chapters = parse_chapters(&doc, BASE_URL, "en");
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().name, "Strip");
        assert_eq!(
            chapters.first().unwrap().url,
            "https://www.commitstrip.com/en/2024/03/09/strip/"
        );
    }
}
