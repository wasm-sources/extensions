#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{NaiveDate, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://ww3.mangafreak.me";
const SOURCE_ID: i64 = 1_201_694_572_804_778_862;
const NAME: &str = "Mangafreak";
const DATE_PATTERN: &str = "%Y/%m/%d";
const GENRE_POSITION: i32 = 1;
const TYPE_POSITION: i32 = 2;
const STATUS_POSITION: i32 = 3;

static FLOAT_LETTER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d+)(\.\d+|[a-i]+\b)?").ok());

const GENRES: &[&str] = &[
    "Act",
    "Adult",
    "Adventure",
    "Ancients",
    "Animated",
    "Comedy",
    "Demons",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Gender Bender",
    "Harem",
    "Horror",
    "Josei",
    "Magic",
    "Martial Arts",
    "Mature",
    "Mecha",
    "Military",
    "Mystery",
    "One Shot",
    "Psychological",
    "Romance",
    "School Life",
    "Sci Fi",
    "Seinen",
    "Shoujo",
    "Shoujoai",
    "Shounen",
    "Shounenai",
    "Slice Of Life",
    "Smut",
    "Sports",
    "Super Power",
    "Supernatural",
    "Tragedy",
    "Vampire",
    "Yaoi",
    "Yuri",
];

const TYPES: &[(&str, &str)] = &[("Both", "0"), ("Manga", "2"), ("Manhwa", "1")];
const STATUSES: &[(&str, &str)] = &[("Both", "0"), ("Completed", "1"), ("Ongoing", "2")];

pub struct Mangafreak {
    info: SourceInfo,
    net: Net,
}

impl Mangafreak {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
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
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((document, base))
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

fn manga_from_element(
    element: ElementRef<'_>,
    url_selector: &str,
    base: &Url,
) -> Result<SManga, SourceError> {
    let thumbnail_url = element
        .select(&selector("img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    let link = element
        .select(&selector(url_selector)?)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
    Ok(SManga {
        title: Some(jsoup_text(link)),
        url: strip_domain(&abs_url(base, link, "href")),
        thumbnail_url,
        ..SManga::default()
    })
}

fn latest_thumbnail(raw: &str) -> String {
    let Ok(url) = Url::parse(raw) else {
        return raw.to_owned();
    };
    let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
    if segments.first() != Some(&"mini_images") || segments.len() < 2 {
        return raw.to_owned();
    }
    let Some(slug) = segments.get(1) else {
        return raw.to_owned();
    };
    let mut full = url.clone();
    full.set_path("/");
    {
        let Ok(mut path) = full.path_segments_mut() else {
            return raw.to_owned();
        };
        path.push("manga_images").push(&format!("{slug}.jpg"));
    }
    full.to_string()
}

fn chapter_number(name: &str) -> f32 {
    let Some(re) = FLOAT_LETTER_RE.as_ref() else {
        return -1.0;
    };
    let Some(found) = re.captures(name) else {
        return -1.0;
    };
    let whole = found.get(1).map_or("", |group| group.as_str());
    let suffix = found.get(2).map_or("", |group| group.as_str());
    if suffix.is_empty() || suffix.starts_with('.') {
        return found
            .get(0)
            .map_or("", |group| group.as_str())
            .parse::<f32>()
            .unwrap_or(-1.0);
    }
    let mut fraction = String::from("0.");
    for letter in suffix.chars() {
        let digit = u32::from(letter) - u32::from('a') + 1;
        fraction.push(char::from_digit(digit, 10).unwrap_or('0'));
    }
    let whole = whole.parse::<f32>().unwrap_or(0.0);
    whole + fraction.parse::<f32>().unwrap_or(0.0)
}

fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), DATE_PATTERN) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| Utc.from_local_datetime(&naive).single())
        .map_or(0, |value| value.timestamp_millis())
}

fn genre_states(changes: &[FilterChange]) -> Vec<TriState> {
    let mut states = vec![TriState::Ignore; GENRES.len()];
    for change in changes {
        if change.position != GENRE_POSITION {
            continue;
        }
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        let Some(position) = usize::try_from(inner.position).ok() else {
            continue;
        };
        if let Some(slot) = states.get_mut(position)
            && let Some(state) = inner.tri_state
        {
            *slot = state;
        }
    }
    states
}

fn type_value(changes: &[FilterChange]) -> String {
    select_value(changes, TYPE_POSITION, TYPES)
}

fn status_value(changes: &[FilterChange]) -> String {
    select_value(changes, STATUS_POSITION, STATUSES)
}

fn select_value(changes: &[FilterChange], position: i32, options: &[(&str, &str)]) -> String {
    let index = changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    options
        .get(index)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn search_url(query: &str, changes: &[FilterChange]) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
        path.pop_if_empty();
        if !query.trim().is_empty() {
            path.push("Find").push(query);
        }
        let genres: String = genre_states(changes)
            .iter()
            .map(|state| match state {
                TriState::Include => '1',
                TriState::Exclude => '2',
                TriState::Ignore => '0',
            })
            .collect();
        path.push("Genre").push(&genres);
        path.push("Type").push(&type_value(changes));
        path.push("Status").push(&status_value(changes));
    }
    Ok(url.to_string())
}

fn parse_details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let thumbnail_url = document
        .select(&selector("div.manga_series_image img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    let title = document
        .select(&selector("div.manga_series_data h5")?)
        .next()
        .map_or_else(String::new, jsoup_text);
    let rows: Vec<String> = document
        .select(&selector("div.manga_series_data > *")?)
        .map(jsoup_text)
        .collect();
    let row = |index: usize| rows.get(index).cloned().unwrap_or_default();
    let status = match row(2).to_lowercase().as_str() {
        "on-going" | "ongoing" => 1,
        "completed" => 2,
        _ => 0,
    };
    let genre = document
        .select(&selector("div.series_sub_genre_list a")?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let description = document
        .select(&selector("div.manga_series_description p")?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(" ");
    Ok(SManga {
        thumbnail_url,
        title: Some(title),
        status,
        author: Some(row(3)),
        artist: Some(row(4)),
        genre: Some(genre),
        description: Some(description),
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let row_selector = selector("div.manga_series_list tr")?;
    let cell_selector = selector("td")?;
    let link_selector = selector("a")?;
    let mut chapters = Vec::new();
    for row in document.select(&row_selector) {
        let Some(link) = row.select(&link_selector).next() else {
            continue;
        };
        let cells: Vec<ElementRef<'_>> = row.select(&cell_selector).collect();
        let name = cells
            .first()
            .map_or_else(String::new, |cell| jsoup_text(*cell));
        let date = cells
            .get(1)
            .map_or_else(String::new, |cell| jsoup_text(*cell));
        chapters.push(SChapter {
            name: name.clone(),
            chapter_number: chapter_number(&name),
            url: strip_domain(&abs_url(base, link, "href")),
            date_upload: parse_date(&date),
            ..SChapter::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

#[async_trait]
impl Source for Mangafreak {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Filters do not work if search bar is empty".to_owned(),
            },
            Filter::Group {
                name: "Genres".to_owned(),
                filters: GENRES
                    .iter()
                    .map(|name| Filter::TriState {
                        name: (*name).to_owned(),
                        default: TriState::Ignore,
                    })
                    .collect(),
            },
            Filter::Select {
                name: "Manga Type".to_owned(),
                values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Manga Status".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ])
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
        let (document, base) = self
            .get_doc(&format!("{BASE_URL}/Genre/All/{page}"))
            .await?;
        let mut mangas = Vec::new();
        for item in document.select(&selector("div.ranking_item")?) {
            mangas.push(manga_from_element(item, "a", &base)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: document.select(&selector("a.next_p")?).next().is_some(),
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = if page == 1 {
            format!("{BASE_URL}/Latest_Releases")
        } else {
            format!("{BASE_URL}/Latest_Releases/{page}")
        };
        let (document, base) = self.get_doc(&url).await?;
        let mut mangas = Vec::new();
        for item in document.select(&selector("div.latest_releases_item")?) {
            let thumbnail_url = item
                .select(&selector("img")?)
                .next()
                .map(|image| latest_thumbnail(&abs_url(&base, image, "src")));
            let Some(link) = item.select(&selector("a")?).next() else {
                continue;
            };
            mangas.push(SManga {
                title: Some(jsoup_text(link)),
                url: strip_domain(&abs_url(&base, link, "href")),
                thumbnail_url,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: document.select(&selector("a.next_p")?).next().is_some(),
        })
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
            return Err(SourceError::Other(
                "getMangaByUrl not implemented".to_owned(),
            ));
        }
        let (document, base) = self.get_doc(&search_url(query, filters)?).await?;
        let mut mangas = Vec::new();
        for item in document.select(&selector("div.manga_search_item, div.mangaka_search_item")?) {
            mangas.push(manga_from_element(item, "h3 a, h5 a", &base)?);
        }
        Ok(MangasPage {
            mangas,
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
        let (document, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        Ok(MangaUpdate {
            manga: parse_details(&document, &base)?,
            chapters: parse_chapters(&document, &base)?,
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
        let (document, base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        Ok(document
            .select(&selector("img#gohere[src]")?)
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
    fn chapter_numbers_handle_lettered_suffixes() {
        assert_eq!(chapter_number("Chapter 1201 - Shuri"), 1201.0);
        assert_eq!(chapter_number("Chapter 12.5"), 12.5);
        assert_eq!(chapter_number("Chapter 5b"), 5.2);
        assert_eq!(chapter_number("Chapter 5ai"), 5.19);
        assert_eq!(chapter_number("Extra"), -1.0);
    }

    #[test]
    fn dates_land_on_utc_midnight() {
        assert_eq!(parse_date("2009/07/06"), 1_246_838_400_000);
        assert_eq!(parse_date("2026/12/3"), 1_796_256_000_000);
        assert_eq!(parse_date("nonsense"), 0);
    }

    #[test]
    fn latest_covers_swap_mini_images_for_the_full_one() {
        assert_eq!(
            latest_thumbnail("https://images.mangafreak.me/mini_images/one_piece/55x85"),
            "https://images.mangafreak.me/manga_images/one_piece.jpg"
        );
        assert_eq!(
            latest_thumbnail("https://images.mangafreak.me/manga_images/one_piece.jpg"),
            "https://images.mangafreak.me/manga_images/one_piece.jpg"
        );
    }

    #[test]
    fn search_paths_follow_the_filter_states() -> Result<(), SourceError> {
        assert_eq!(
            search_url("love", &[])?,
            "https://ww3.mangafreak.me/Find/love/Genre/000000000000000000000000000000000000000/Type/0/Status/0"
        );
        let type_change = FilterChange {
            position: TYPE_POSITION,
            select_state: Some(1),
            ..FilterChange::default()
        };
        assert_eq!(type_value(&[type_change]), "2");
        let genre_change = FilterChange {
            position: GENRE_POSITION,
            group_change: Some(Box::new(FilterChange {
                position: 0,
                tri_state: Some(TriState::Include),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        let states = genre_states(&[genre_change]);
        assert_eq!(
            *states.first().expect("expected test fixture entry"),
            TriState::Include
        );
        assert_eq!(
            *states.get(1).expect("expected test fixture entry"),
            TriState::Ignore
        );
        Ok(())
    }
}
