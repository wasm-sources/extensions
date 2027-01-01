#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Element, ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::element_to_markdown;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://ninkocomics.com";
const HOST: &str = "ninkocomics.com";
const SOURCE_ID: i64 = 6_441_436_063_565_688_111;
const NAME: &str = "Ninko Comics";
const SHOW_LOCKED_PREF: &str = "show_locked";
const LOCKED_PREFIX: &str = "\u{1f512} ";
const DATE_PATTERN: &str = "%b %d, %Y";
const ZONE_OFFSET_SECONDS: i32 = 7 * 3600;

const SORTS: &[(&str, &str)] = &[
    ("Latest update", "latest"),
    ("Most read", "popular"),
    ("Newest", "new"),
    ("A-Z", "title"),
];

const GENRES: &[(&str, &str)] = &[
    ("All genres", ""),
    ("Action", "action"),
    ("Adventure", "adventure"),
    ("Comedy", "comedy"),
    ("Crime", "crime"),
    ("Drama", "drama"),
    ("Fantasy", "fantasy"),
    ("Harem", "harem"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Isekai", "isekai"),
    ("Martial Arts", "martial-arts"),
    ("Mature", "mature"),
    ("Murim", "murim"),
    ("Mystery", "mystery"),
    ("Sci-Fi", "sci-fi"),
    ("Slice of Life", "slice-of-life"),
    ("Sports", "sports"),
    ("Superhero", "superhero"),
    ("Tragedy", "tragedy"),
    ("Wuxia", "wuxia"),
];

const STATUSES: &[(&str, &str)] = &[
    ("Any status", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
    ("Dropped", "dropped"),
];

const SORT_POSITION: i32 = 1;
const GENRE_POSITION: i32 = 2;
const STATUS_POSITION: i32 = 3;

#[derive(Deserialize)]
struct SeriesDto {
    name: String,
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    genre: Vec<String>,
    #[serde(default)]
    author: Option<AuthorDto>,
    #[serde(default, rename = "alternateName")]
    alternate_name: Vec<String>,
}

#[derive(Deserialize)]
struct AuthorDto {
    name: String,
}

#[derive(Deserialize)]
struct PagesDto {
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    url: String,
}

pub struct Ninkocomics {
    info: SourceInfo,
    net: Net,
    show_locked: Mutex<bool>,
}

impl Ninkocomics {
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
            show_locked: Mutex::new(false),
        }
    }

    fn is_show_locked(&self) -> bool {
        self.show_locked.lock().is_ok_and(|value| *value)
    }

    fn site_url(segments: &[&str]) -> Result<Url, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
            path.pop_if_empty();
            for segment in segments {
                path.push(segment);
            }
            path.push("");
        }
        Ok(url)
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        Ok((document, base))
    }

    async fn read<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn comics(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_doc(url).await?;
        Ok(MangasPage {
            mangas: poster_list(&document, &base)?,
            has_next_page: false,
        })
    }

    async fn get_comics(
        &self,
        sort: &str,
        genre: &str,
        status: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Self::site_url(&["comics"])?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("sort", sort);
            if !genre.is_empty() {
                pairs.append_pair("genre", genre);
            }
            if !status.is_empty() {
                pairs.append_pair("status", status);
            }
        }
        self.comics(url.as_str()).await
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let host = url
            .host_str()
            .unwrap_or_default()
            .trim_start_matches("www.");
        if host != HOST {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        let Some(slug) = segments.get(1).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let path = match segments.first() {
            Some(&"comic") => format!("/comic/{slug}/"),
            Some(&"chapter") => {
                let chapter_path = format!("/chapter/{slug}/");
                let (document, base) = self.get_doc(&format!("{BASE_URL}{chapter_path}")).await?;
                let link = document
                    .select(&selector(r#"a[href^="/comic/"]"#)?)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing comic link".to_owned()))?;
                let href = abs_url(&base, link, "href");
                let parsed = Url::parse(&href)
                    .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
                parsed.path().to_owned()
            }
            _ => return Ok(None),
        };
        let manga = SManga {
            url: path,
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }

    fn preferences_list(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(SHOW_LOCKED_PREF.to_owned()),
            title: Some("Show locked chapters".to_owned()),
            summary: Some("Early access chapters that cost coins until their free day".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.is_show_locked()),
            default: false,
        }]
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

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(|_| raw_url.to_owned(), |parsed| parsed.path().to_owned())
}

fn poster_list(document: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let poster_selector = selector(r#"a.rk-poster[href^="/comic/"]"#)?;
    let title_selector = selector("span.line-clamp-2")?;
    let image_selector = selector("img")?;
    let mut mangas = Vec::new();
    for poster in document.select(&poster_selector) {
        let title = poster
            .select(&title_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing poster title".to_owned()))?;
        let thumbnail_url = poster
            .select(&image_selector)
            .next()
            .map(|image| abs_url(base, image, "src"));
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, poster, "href")),
            title: Some(jsoup_text(title)),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn parse_chapter_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(raw.trim(), DATE_PATTERN) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(ZONE_OFFSET_SECONDS) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|time| offset.from_local_datetime(&time).single())
        .map_or(0, |value| value.timestamp_millis())
}

fn markdown_sections(sections: &[String]) -> Option<String> {
    let kept: Vec<&String> = sections
        .iter()
        .filter(|section| !section.trim().is_empty())
        .collect();
    if kept.is_empty() {
        return None;
    }
    Some(
        kept.iter()
            .map(|section| section.as_str())
            .collect::<Vec<_>>()
            .join("\n\n"),
    )
}

fn alt_titles_section(titles: &[String]) -> Option<String> {
    let mut seen = HashSet::new();
    let items: Vec<String> = titles
        .iter()
        .map(|title| title.trim())
        .filter(|title| !title.is_empty())
        .filter(|title| seen.insert((*title).to_owned()))
        .map(markdown::escape_markdown)
        .collect();
    if items.is_empty() {
        return None;
    }
    let mut out = String::from("**Alternative Names:**");
    for item in &items {
        out.push_str("\n- ");
        out.push_str(item);
    }
    Some(out)
}

fn series_to_manga(
    series: &SeriesDto,
    path: &str,
    synopsis: Option<ElementRef<'_>>,
    schedule: Option<&str>,
    base: &Url,
    status: i32,
) -> SManga {
    let genre = series.genre.join(", ");
    let mut sections = Vec::new();
    if let Some(schedule) = schedule.map(str::trim).filter(|fact| !fact.is_empty()) {
        sections.push(markdown::escape_markdown(schedule));
    }
    if let Some(synopsis) = synopsis {
        sections.push(element_to_markdown(synopsis, base));
    }
    if let Some(titles) = alt_titles_section(&series.alternate_name) {
        sections.push(titles);
    }
    SManga {
        url: path.to_owned(),
        title: Some(series.name.clone()),
        thumbnail_url: series.image.clone(),
        author: series.author.as_ref().map(|author| author.name.clone()),
        genre: (!genre.is_empty()).then_some(genre),
        alt_titles: series.alternate_name.clone(),
        description: markdown_sections(&sections),
        status,
        ..SManga::default()
    }
}

fn badge_status(badges: &[String]) -> i32 {
    if badges.iter().any(|badge| badge == "Ongoing") {
        1
    } else if badges.iter().any(|badge| badge == "Completed") {
        2
    } else if badges.iter().any(|badge| badge == "Hiatus") {
        5
    } else if badges.iter().any(|badge| badge == "Dropped") {
        7
    } else {
        0
    }
}

fn select_value(change: Option<&FilterChange>, options: &[(&str, &str)], default: usize) -> String {
    let index = change
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(default);
    options
        .get(index)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn option_labels(options: &[(&str, &str)]) -> Vec<String> {
    options
        .iter()
        .map(|(label, _)| (*label).to_owned())
        .collect()
}

#[async_trait]
impl Source for Ninkocomics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Filters are ignored when searching by text".to_owned(),
            },
            Filter::Select {
                name: "Sort".to_owned(),
                values: option_labels(SORTS),
                default: 1,
            },
            Filter::Select {
                name: "Genre".to_owned(),
                values: option_labels(GENRES),
                default: 0,
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: option_labels(STATUSES),
                default: 0,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(value) = value
            && let Ok(mut show_locked) = self.show_locked.lock()
        {
            *show_locked = value;
        }
        Ok(self.preferences_list())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.get_comics("popular", "", "").await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.get_comics("latest", "", "").await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = self.get_manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        if query.trim().is_empty() {
            let sort = select_value(
                filters
                    .iter()
                    .find(|change| change.position == SORT_POSITION),
                SORTS,
                1,
            );
            let genre = select_value(
                filters
                    .iter()
                    .find(|change| change.position == GENRE_POSITION),
                GENRES,
                0,
            );
            let status = select_value(
                filters
                    .iter()
                    .find(|change| change.position == STATUS_POSITION),
                STATUSES,
                0,
            );
            return self.get_comics(&sort, &genre, &status).await;
        }
        let mut url = Self::site_url(&["search"])?;
        url.query_pairs_mut().append_pair("q", query.trim());
        self.comics(url.as_str()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let script = document
            .select(&selector(r#"script[type="application/ld+json"]"#)?)
            .find(|script| script.text().collect::<String>().contains("ComicSeries"))
            .ok_or_else(|| SourceError::Other("missing ComicSeries".to_owned()))?;
        let series: SeriesDto = serde_json::from_str(&script.text().collect::<String>())
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let title = document
            .select(&selector("h1")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
        let badges: Vec<String> = title.prev_sibling_element().map_or_default(|badges| {
            badges
                .children()
                .filter_map(ElementRef::wrap)
                .map(jsoup_text)
                .collect()
        });
        let status = badge_status(&badges);
        let schedule = badges
            .iter()
            .find(|badge| badge.starts_with("New chapter"))
            .map(String::as_str);
        let synopsis = document.select(&selector("[data-clamp]")?).next();
        let mut details = series_to_manga(&series, &manga.url, synopsis, schedule, &base, status);
        details.initialized = true;

        let show_locked = self.is_show_locked();
        let mut chapter_list = Vec::new();
        for link in document.select(&selector("li[data-chapter-id] > a")?) {
            let locked = link.attr("data-unlock").is_some();
            if locked && !show_locked {
                continue;
            }
            let Some(chapter_title) = link.select(&selector("span.min-w-0 > span")?).next() else {
                continue;
            };
            let title = jsoup_text(chapter_title);
            let name = if locked {
                format!("{LOCKED_PREFIX}{title}")
            } else {
                title
            };
            let date = link
                .select(&selector("[data-percent-label]")?)
                .next()
                .and_then(|label| label.attr("title").map(str::to_owned));
            chapter_list.push(SChapter {
                content_access: if locked {
                    ext_common::api::ContentAccess::Locked
                } else {
                    ext_common::api::ContentAccess::Open
                },
                url: strip_domain(&abs_url(&base, link, "href")),
                name,
                date_upload: parse_chapter_date(date.as_deref()),
                ..SChapter::default()
            });
        }
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = Self::chapter_url(chapter);
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let pages_url = {
            let (document, _) = self.get_doc(&chapter_url).await?;
            document
                .select(&selector("[data-pages-url]")?)
                .next()
                .map(|element| abs_url(&base, element, "data-pages-url"))
                .filter(|url| !url.is_empty())
        };
        let Some(pages_url) = pages_url else {
            return Ok(Vec::new());
        };
        let pages: PagesDto = self.read(&pages_url).await?;
        let mut out = Vec::new();
        for (index, page) in pages.pages.iter().enumerate() {
            let Ok(image_url) = base.join(&page.url) else {
                return Err(SourceError::Other(format!("invalid url {}", page.url)));
            };
            out.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url.to_string()),
                music_key: None,
            });
        }
        Ok(out)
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
    fn site_urls_end_with_a_slash() -> Result<(), SourceError> {
        assert_eq!(
            Ninkocomics::site_url(&["comics"])?.as_str(),
            "https://ninkocomics.com/comics/"
        );
        assert_eq!(
            Ninkocomics::site_url(&["chapter", "hero-killer-chapter-300"])?.as_str(),
            "https://ninkocomics.com/chapter/hero-killer-chapter-300/"
        );
        Ok(())
    }

    #[test]
    fn chapter_dates_are_midnight_in_the_site_zone() {
        assert_eq!(parse_chapter_date(Some("Nov 19, 2026")), 1_795_021_200_000);
        assert_eq!(parse_chapter_date(Some("Dec 3, 2026")), 1_796_230_800_000);
        assert_eq!(parse_chapter_date(Some("nonsense")), 0);
        assert_eq!(parse_chapter_date(None), 0);
    }

    #[test]
    fn badges_pick_the_status() {
        assert_eq!(
            badge_status(&[
                "Comic".to_owned(),
                "Ongoing".to_owned(),
                "New chapter every Thursday".to_owned()
            ]),
            1
        );
        assert_eq!(badge_status(&["Completed".to_owned()]), 2);
        assert_eq!(badge_status(&["Hiatus".to_owned()]), 5);
        assert_eq!(badge_status(&["Dropped".to_owned()]), 7);
        assert_eq!(badge_status(&[]), 0);
    }

    #[test]
    fn select_values_fall_back_to_the_filter_defaults() {
        assert_eq!(select_value(None, SORTS, 1), "popular");
        assert_eq!(select_value(None, GENRES, 0), "");
        let change = FilterChange {
            position: 1,
            select_state: Some(3),
            ..FilterChange::default()
        };
        assert_eq!(select_value(Some(&change), SORTS, 1), "title");
    }
}
