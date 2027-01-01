mod html;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::form_urlencoded;

use crate::html::{abs_url, doc_base_url, jsoup_text, own_text, parse_selector, stored_url};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://demonicscans.org";
const SOURCE_ID: i64 = 2_900_023_289_777_642_714;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const DATE_FORMAT: &str = "%Y-%m-%d";

const SORT: &[(&str, &str); 2] = &[("Top Views", "VIEWS DESC"), ("A To Z", "NAME ASC")];
const STATUS: &[(&str, &str); 3] = &[
    ("All", "all"),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
];
const GENRES: &[(&str, &str)] = &[
    ("Action", "1"),
    ("Adventure", "2"),
    ("Comedy", "3"),
    ("Cooking", "34"),
    ("Doujinshi", "25"),
    ("Drama", "4"),
    ("Ecchi", "19"),
    ("Fantasy", "5"),
    ("Gender Bender", "30"),
    ("Harem", "10"),
    ("Historical", "28"),
    ("Horror", "8"),
    ("Isekai", "33"),
    ("Josei", "31"),
    ("Martial Arts", "6"),
    ("Mature", "22"),
    ("Mecha", "32"),
    ("Mystery", "15"),
    ("One Shot", "26"),
    ("Psychological", "11"),
    ("Romance", "12"),
    ("School Life", "13"),
    ("Sci-fi", "16"),
    ("Seinen", "17"),
    ("Shoujo", "14"),
    ("Shoujo Ai", "23"),
    ("Shounen", "7"),
    ("Shounen Ai", "29"),
    ("Slice of Life", "21"),
    ("Smut", "27"),
    ("Sports", "20"),
    ("Supernatural", "9"),
    ("Tragedy", "18"),
    ("Webtoons", "24"),
];

pub struct MangaDemon {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

#[derive(Default)]
struct SearchState {
    sort: usize,
    status: usize,
    genres: Vec<bool>,
}

fn missing(selector: &str) -> SourceError {
    SourceError::Other(format!("missing element {selector}"))
}

fn required<'a>(parent: ElementRef<'a>, css: &str) -> Result<ElementRef<'a>, SourceError> {
    parent
        .select(&parse_selector(css)?)
        .next()
        .ok_or_else(|| missing(css))
}

fn encode_query(value: &str) -> String {
    form_urlencoded::byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

fn parse_date(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), DATE_FORMAT) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |dt| dt.timestamp_millis())
}

fn build_filters() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Ignored when using text search".to_owned(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Select {
            name: "Sort".to_owned(),
            values: SORT.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: STATUS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Group {
            name: "Genre".to_owned(),
            filters: GENRES
                .iter()
                .map(|(label, _)| Filter::CheckBox {
                    name: (*label).to_owned(),
                    default: false,
                })
                .collect(),
        },
    ]
}

fn search_state(changes: &[FilterChange]) -> SearchState {
    let mut state = SearchState {
        genres: vec![false; GENRES.len()],
        ..SearchState::default()
    };
    for change in changes {
        match change.position {
            2 => {
                if let Some(index) = change
                    .select_state
                    .and_then(|value| usize::try_from(value).ok())
                    .filter(|index| *index < SORT.len())
                {
                    state.sort = index;
                }
            }
            3 => {
                if let Some(index) = change
                    .select_state
                    .and_then(|value| usize::try_from(value).ok())
                    .filter(|index| *index < STATUS.len())
                {
                    state.status = index;
                }
            }
            4 => {
                if let Some(inner) = change.group_change.as_deref()
                    && inner.check_box_state == Some(true)
                    && let Ok(index) = usize::try_from(inner.position)
                    && let Some(slot) = state.genres.get_mut(index)
                {
                    *slot = true;
                }
            }
            _ => {}
        }
    }
    state
}

fn filter_search_url(page: i32, filters: &[FilterChange]) -> String {
    let state = search_state(filters);
    let mut url = format!("{BASE_URL}/advanced.php?list={page}");
    url.push_str("&orderby=");
    url.push_str(&encode_query(SORT.get(state.sort).unwrap_or(&SORT[0]).1));
    url.push_str("&status=");
    url.push_str(STATUS.get(state.status).unwrap_or(&STATUS[0]).1);
    for (index, checked) in state.genres.iter().enumerate() {
        if *checked && let Some((_, id)) = GENRES.get(index) {
            url.push_str("&genre[]=");
            url.push_str(id);
        }
    }
    url
}

fn has_next_page(doc: &Html) -> Result<bool, SourceError> {
    let selector = parse_selector("div.pagination > ul > a > li")?;
    Ok(doc
        .select(&selector)
        .any(|element| jsoup_text(element).to_lowercase().contains("next")))
}

fn manga_list_page(doc: &Html, base: &url::Url) -> Result<MangasPage, SourceError> {
    let selector = parse_selector("div#advanced-content > div.advanced-element")?;
    let mut mangas = Vec::new();
    for element in doc.select(&selector) {
        let link = required(element, "a")?;
        let heading = required(element, "h1")?;
        let thumbnail_url = element
            .select(&parse_selector("img")?)
            .next()
            .map(|image| abs_url(base, image, "src"));
        mangas.push(SManga {
            url: stored_url(link.attr("href").unwrap_or("")),
            title: Some(own_text(heading)),
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(doc)?,
    })
}

fn latest_page(doc: &Html, base: &url::Url) -> Result<MangasPage, SourceError> {
    let selector = parse_selector("div#updates-container > div.updates-element")?;
    let badge = parse_selector(".toffee-badge")?;
    let mut mangas = Vec::new();
    for element in doc.select(&selector) {
        if element.select(&badge).next().is_some() {
            continue;
        }
        let info = required(element, "div.updates-element-info")?;
        let link = required(info, "a")?;
        let thumbnail = required(element, "div.thumb img")?;
        mangas.push(SManga {
            url: stored_url(link.attr("href").unwrap_or("")),
            title: Some(own_text(link)),
            thumbnail_url: Some(abs_url(base, thumbnail, "src")),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(doc)?,
    })
}

fn search_page(doc: &Html, base: &url::Url) -> Result<MangasPage, SourceError> {
    let selector = parse_selector("body > a[href]")?;
    let mut mangas = Vec::new();
    for element in doc.select(&selector) {
        let title = required(element, "div.seach-right > div")?;
        let image = required(element, "img")?;
        mangas.push(SManga {
            url: stored_url(element.attr("href").unwrap_or("")),
            title: Some(own_text(title)),
            thumbnail_url: Some(abs_url(base, image, "src")),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn stat_value(doc: &Html, label: &str) -> Result<String, SourceError> {
    let rows = parse_selector("div#manga-info-stats > div")?;
    let cells = parse_selector("li")?;
    for row in doc.select(&rows) {
        let mut values = row.select(&cells);
        let Some(first) = values.next() else {
            continue;
        };
        if !jsoup_text(first).to_lowercase().contains(label) {
            continue;
        }
        return Ok(values.next().map_or_else(String::new, jsoup_text));
    }
    Ok(String::new())
}

fn parse_author(author: &str) -> Option<String> {
    if author.to_lowercase().contains("updating") {
        None
    } else {
        Some(author.to_owned())
    }
}

fn parse_status(status: &str) -> i32 {
    let lower = status.to_lowercase();
    if lower.contains("ongoing") {
        ONGOING
    } else if lower.contains("completed") {
        COMPLETED
    } else {
        0
    }
}

fn parse_details(manga: SManga, doc: &Html, base: &url::Url) -> Result<SManga, SourceError> {
    let container = doc
        .select(&parse_selector("div#manga-info-container")?)
        .next()
        .ok_or_else(|| missing("div#manga-info-container"))?;
    let title = required(container, "h1.big-fat-titles")?;
    let image = required(container, "div#manga-page img")?;
    let genre_selector = parse_selector("div.genres-list > li")?;
    let genre = doc
        .select(&genre_selector)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let description = required(
        container,
        "div#manga-info-rightColumn > div > div.white-font",
    )?;
    Ok(SManga {
        title: Some(own_text(title)),
        thumbnail_url: Some(abs_url(base, image, "src")),
        genre: Some(genre),
        description: Some(jsoup_text(description)),
        author: parse_author(&stat_value(doc, "author")?),
        status: parse_status(&stat_value(doc, "status")?),
        initialized: true,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..manga
    })
}

fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let selector = parse_selector("div#chapters-list a.chplinks")?;
    let mut chapters = Vec::new();
    for element in doc.select(&selector) {
        let date = element
            .select(&parse_selector("span")?)
            .next()
            .map(own_text);
        chapters.push(SChapter {
            url: stored_url(element.attr("href").unwrap_or("")),
            name: own_text(element),
            date_upload: parse_date(date.as_deref()),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

impl MangaDemon {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Manga Demon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Manga Demon ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, url::Url), SourceError> {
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
}

#[async_trait]
impl Source for MangaDemon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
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
        let url = format!("{BASE_URL}/advanced.php?list={page}&status=all&orderby=VIEWS%20DESC");
        let (doc, base) = self.get_doc(url).await?;
        manga_list_page(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(format!("{BASE_URL}/lastupdates.php?list={page}"))
            .await?;
        latest_page(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.is_empty() {
            let (doc, base) = self.get_doc(filter_search_url(page, filters)).await?;
            return manga_list_page(&doc, &base);
        }
        let (doc, base) = self
            .get_doc(format!(
                "{BASE_URL}/search.php?manga={}",
                encode_query(query)
            ))
            .await?;
        search_page(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(Self::manga_url(&manga)).await?;
        let details = parse_details(manga, &doc, &base)?;
        let chapters = parse_chapters(&doc)?;
        Ok(MangaUpdate {
            manga: details,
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
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(Self::chapter_url(chapter)).await?;
        let selector = parse_selector("div > img.imgholder")?;
        Ok(doc
            .select(&selector)
            .enumerate()
            .map(|(index, element)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, element, "src")),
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

    #[test]
    fn dates_resolve_to_the_start_of_the_day() {
        assert_eq!(parse_date(Some("2024-01-01")), 1_704_042_000_000);
        assert_eq!(parse_date(Some(" 2024-01-01 ")), 1_704_042_000_000);
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("01/01/2024")), 0);
    }

    #[test]
    fn filter_urls_follow_the_site_parameter_order() {
        let changes = [
            FilterChange {
                position: 2,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: 4,
                group_change: Some(Box::new(FilterChange {
                    position: 0,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ];
        assert_eq!(
            filter_search_url(2, &changes),
            "https://demonicscans.org/advanced.php?list=2&orderby=NAME%20ASC&status=all&genre[]=1"
        );
    }
}
