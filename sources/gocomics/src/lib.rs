#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;
mod nextjs;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Datelike, Days, NaiveDate, TimeZone};
use chrono_tz::America::New_York;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use tokio::sync::mpsc::Sender;

use crate::markdown::build_description;
use crate::nextjs::extract_rsc;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.gocomics.com";
const FREE_DAYS: u64 = 14;
const ID_EN: i64 = 5_960_491_017_424_675_036;
const ID_ES: i64 = 343_600_051_336_441_579;

pub struct GoComics {
    info: SourceInfo,
    spanish: bool,
    net: Net,
    now: Clock,
}

impl GoComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let spanish = lang == "es";
        Self {
            info: SourceInfo {
                id: if spanish { ID_ES } else { ID_EN },
                name: "GoComics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("GoComics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            spanish,
            net,
            now,
        }
    }

    fn feature_language(&self) -> &'static str {
        if self.spanish { "Spanish" } else { "English" }
    }

    fn today(&self) -> NaiveDate {
        New_York
            .timestamp_millis_opt((self.now)())
            .single()
            .map_or_else(
                || NaiveDate::from_ymd_opt(1970, 1, 1).unwrap_or_default(),
                |datetime| datetime.date_naive(),
            )
    }

    async fn fetch_features(&self) -> Result<Vec<FeatureDto>, SourceError> {
        let request = Request::get(format!("{BASE_URL}/comics/a-to-z"))
            .header("RSC", "1")
            .header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        let content_type = response.header("content-type").unwrap_or_default();
        if !content_type.contains("text/x-component") {
            return Err(SourceError::Other(format!(
                "unsupported content type for a Next.js payload: {content_type}"
            )));
        }
        let body = response.text();
        let language = self.feature_language();
        let found = extract_rsc(&body, &|value| value.get("groupedFeatures").is_some())
            .ok_or_else(|| SourceError::Other("missing catalogue payload".to_owned()))?;
        let catalogue: CatalogueDto = serde_json::from_value(found)
            .map_err(|error| SourceError::Other(format!("invalid catalogue: {error}")))?;
        Ok(catalogue
            .grouped_features
            .into_iter()
            .flat_map(|group| group.items)
            .filter(|feature| feature.feature_language == language)
            .collect())
    }

    async fn details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", manga.url)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let selector = parse_selector(r#"script[type="application/ld+json"]"#)?;
        let data = doc
            .select(&selector)
            .find(|script| {
                script
                    .text()
                    .collect::<String>()
                    .contains("\"ComicSeries\"")
            })
            .map(|script| script.text().collect::<String>())
            .ok_or_else(|| SourceError::Other("missing ComicSeries data".to_owned()))?;
        let series: ComicSeriesDto = serde_json::from_str(&data)
            .map_err(|error| SourceError::Other(format!("invalid ComicSeries: {error}")))?;
        Ok(SManga {
            url: manga.url.clone(),
            title: Some(series.name),
            author: joined(series.author.into_iter().map(|person| person.name)),
            description: series.description.as_deref().and_then(build_description),
            ..SManga::default()
        })
    }

    async fn strips(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let today = self.today();
        let url = feature_runs_url(&manga.url, today)?;
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        let runs: FeatureRunsDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid feature runs: {error}")))?;
        let mut dates = Vec::with_capacity(runs.dates.len());
        for value in runs.dates {
            dates.push(parse_date(&value)?);
        }
        dates.sort_unstable_by(|left, right| right.cmp(left));
        Ok(dates
            .into_iter()
            .map(|date| SChapter {
                url: format!("{}/{}", manga.url, date.format("%Y/%m/%d")),
                name: self.chapter_name(date),
                date_upload: start_of_day(date),
                chapter_number: chapter_number(date),
                scanlator: None,
                ..SChapter::default()
            })
            .collect())
    }

    fn chapter_name(&self, date: NaiveDate) -> String {
        if self.spanish {
            format!(
                "{} de {} de {}",
                date.day(),
                month_es(date.month()),
                date.year()
            )
        } else {
            format!("{} {}, {}", month_en(date.month()), date.day(), date.year())
        }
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

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogueDto {
    grouped_features: Vec<FeatureGroupDto>,
}

#[derive(serde::Deserialize)]
struct FeatureGroupDto {
    items: Vec<FeatureDto>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct FeatureDto {
    name: String,
    slug: String,
    updated_today: bool,
    creators: Vec<String>,
    badge_image: Option<ImageDto>,
    categories: Vec<CategoryDto>,
    feature_language: String,
}

#[derive(serde::Deserialize)]
struct ImageDto {
    url: String,
}

#[derive(serde::Deserialize)]
struct CategoryDto {
    name: String,
}

#[derive(serde::Deserialize)]
struct ComicSeriesDto {
    name: String,
    description: Option<String>,
    #[serde(default)]
    author: Vec<PersonDto>,
}

#[derive(serde::Deserialize)]
struct PersonDto {
    name: String,
}

#[derive(serde::Deserialize)]
struct FeatureRunsDto {
    dates: Vec<String>,
}

impl FeatureDto {
    fn matches(&self, query: &str) -> bool {
        let needle = query.to_lowercase();
        self.name.to_lowercase().contains(&needle)
            || self
                .creators
                .iter()
                .any(|creator| creator.to_lowercase().contains(&needle))
            || self
                .categories
                .iter()
                .any(|category| category.name.to_lowercase().contains(&needle))
    }

    fn to_manga(&self) -> SManga {
        SManga {
            url: format!("/{}", self.slug),
            title: Some(self.name.clone()),
            author: joined(self.creators.iter().cloned()),
            genre: joined(self.categories.iter().map(|category| category.name.clone())),
            thumbnail_url: self.badge_image.as_ref().map(|image| image.url.clone()),
            ..SManga::default()
        }
    }
}

fn joined(items: impl Iterator<Item = String>) -> Option<String> {
    let joined = items.collect::<Vec<_>>().join(", ");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn feature_runs_url(manga_url: &str, today: NaiveDate) -> Result<String, SourceError> {
    let mut url = url::Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    let after = today - Days::new(FREE_DAYS - 1);
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("base url cannot be a path".to_owned()))?
        .extend([
            "api",
            "service",
            "v2",
            "assets",
            "feature-runs",
            manga_url.trim_start_matches('/'),
        ]);
    url.query_pairs_mut()
        .append_pair("dateAfter", &after.format("%Y-%m-%d").to_string())
        .append_pair("dateBefore", &today.format("%Y-%m-%d").to_string());
    Ok(url.into())
}

fn parse_date(value: &str) -> Result<NaiveDate, SourceError> {
    let date = value.split('T').next().unwrap_or(value);
    NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .map_err(|error| SourceError::Other(format!("invalid date {value}: {error}")))
}

fn start_of_day(date: NaiveDate) -> i64 {
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| New_York.from_local_datetime(&naive).single())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn chapter_number(date: NaiveDate) -> f32 {
    let epoch = NaiveDate::from_ymd_opt(1970, 1, 1);
    let days = epoch.map_or(0, |epoch| date.signed_duration_since(epoch).num_days());
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "chapter numbers are small epoch-day based f32 values"
    )]
    let number = days as f32 / 100_000.0;
    number
}

fn month_en(month: u32) -> &'static str {
    match month {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        _ => "December",
    }
}

fn month_es(month: u32) -> &'static str {
    match month {
        1 => "enero",
        2 => "febrero",
        3 => "marzo",
        4 => "abril",
        5 => "mayo",
        6 => "junio",
        7 => "julio",
        8 => "agosto",
        9 => "septiembre",
        10 => "octubre",
        11 => "noviembre",
        _ => "diciembre",
    }
}

#[async_trait]
impl Source for GoComics {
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
        Ok(MangasPage {
            mangas: self
                .fetch_features()
                .await?
                .iter()
                .map(FeatureDto::to_manga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: self
                .fetch_features()
                .await?
                .iter()
                .filter(|feature| feature.updated_today)
                .map(FeatureDto::to_manga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        Ok(MangasPage {
            mangas: self
                .fetch_features()
                .await?
                .iter()
                .filter(|feature| feature.matches(trimmed))
                .map(FeatureDto::to_manga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut manga = if fetch_details {
            self.details(&manga).await?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.strips(&manga).await?
        } else {
            chapters
        };
        manga.initialized = true;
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
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        if doc
            .select(&parse_selector("[data-testid=paywall-contents]")?)
            .next()
            .is_some()
        {
            return Ok(Vec::new());
        }
        let meta = doc
            .select(&parse_selector(r#"meta[property="og:image"]"#)?)
            .next()
            .ok_or_else(|| SourceError::Other("missing og:image".to_owned()))?;
        Ok(vec![Page {
            index: 0,
            url: String::new(),
            image_url: Some(meta.attr("content").unwrap_or_default().to_owned()),
            music_key: None,
        }])
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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
    fn feature_runs_urls_carry_the_free_window() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        assert_eq!(
            feature_runs_url("/1-and-done", today).unwrap(),
            "https://www.gocomics.com/api/service/v2/assets/feature-runs/1-and-done?dateAfter=2026-11-23&dateBefore=2026-12-06"
        );
    }

    #[test]
    fn chapter_names_follow_the_source_language() {
        let net = Net::Tape("unused".into());
        let date = NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        let en = GoComics::new("en", net.clone(), Arc::new(|| 0));
        let es = GoComics::new("es", net, Arc::new(|| 0));
        assert_eq!(en.chapter_name(date), "December 6, 2026");
        assert_eq!(es.chapter_name(date), "6 de diciembre de 2026");
    }

    #[test]
    fn chapter_dates_use_the_site_time_zone() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        assert_eq!(start_of_day(date), 1_796_533_200_000);
        assert!((chapter_number(date) - 0.207_93).abs() < 0.000_01);
    }

    #[test]
    fn dates_are_read_from_the_timestamp_prefix() {
        assert_eq!(
            parse_date("2026-11-23T00:00:00").unwrap(),
            NaiveDate::from_ymd_opt(2026, 11, 23).unwrap()
        );
        assert!(parse_date("yesterday").is_err());
    }

    #[test]
    fn today_comes_from_the_injected_clock_in_new_york() {
        let net = Net::Tape("unused".into());
        let late = GoComics::new("en", net.clone(), Arc::new(|| 1_796_533_140_000));
        let midnight = GoComics::new("en", net, Arc::new(|| 1_796_533_200_000));
        assert_eq!(
            late.today(),
            NaiveDate::from_ymd_opt(2026, 12, 5).unwrap(),
            "04:59 UTC is still the previous day in New York"
        );
        assert_eq!(
            midnight.today(),
            NaiveDate::from_ymd_opt(2026, 12, 6).unwrap(),
            "05:00 UTC is midnight in New York"
        );
    }

    #[test]
    fn queries_match_names_creators_and_categories() {
        let feature = FeatureDto {
            name: "9 Chickweed Lane".to_owned(),
            slug: "9-chickweed-lane".to_owned(),
            updated_today: false,
            creators: vec!["Brooke McEldowney".to_owned()],
            badge_image: None,
            categories: vec![CategoryDto {
                name: "Relationship Comics".to_owned(),
            }],
            feature_language: "English".to_owned(),
        };
        assert!(feature.matches("chick"));
        assert!(feature.matches("mceldowney"));
        assert!(feature.matches("RELATIONSHIP"));
        assert!(feature.matches(""));
        assert!(!feature.matches("ziggy"));
        let manga = feature.to_manga();
        assert_eq!(manga.url, "/9-chickweed-lane");
        assert_eq!(manga.author.as_deref(), Some("Brooke McEldowney"));
        assert_eq!(manga.genre.as_deref(), Some("Relationship Comics"));
        assert_eq!(manga.thumbnail_url, None);
    }
}
