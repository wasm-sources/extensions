mod html;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, Preference, SChapter, SManga,
    Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, elements_text, jsoup_text, strip_domain};

#[cfg(target_arch = "wasm32")]
mod wasm;

pub const BASE_URL: &str = "https://mangapill.com";
const SOURCE_ID: i64 = 8_448_310_129_093_543_312;
const SOURCE_NAME: &str = "MangaPill";

const TYPES: &[(&str, &str)] = &[
    ("All", ""),
    ("Manga", "manga"),
    ("Novel", "novel"),
    ("One-Shot", "one-shot"),
    ("Doujinshi", "doujinshi"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Oel", "oel"),
];
const STATUSES: &[(&str, &str)] = &[
    ("All", ""),
    ("Publishing", "publishing"),
    ("Finished", "finished"),
    ("On Hiatus", "on hiatus"),
    ("Discontinued", "discontinued"),
    ("Not yet Published", "not yet published"),
];
const GENRES: &[&str] = &[
    "Action",
    "Adventure",
    "Cars",
    "Comedy",
    "Dementia",
    "Demons",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Game",
    "Harem",
    "Hentai",
    "Historical",
    "Horror",
    "Josei",
    "Kids",
    "Magic",
    "Martial Arts",
    "Mecha",
    "Military",
    "Music",
    "Mystery",
    "Parody",
    "Police",
    "Psychological",
    "Romance",
    "Samurai",
    "School",
    "Sci-Fi",
    "Seinen",
    "Shoujo",
    "Shoujo Ai",
    "Shounen",
    "Shounen Ai",
    "Slice of Life",
    "Space",
    "Sports",
    "Super Power",
    "Supernatural",
    "Thriller",
    "Vampire",
    "Yaoi",
    "Yuri",
];

const STATUS_POSITION: i32 = 2;
const TYPE_POSITION: i32 = 3;
const GENRE_POSITION: i32 = 4;

struct Selectors {
    cards: Selector,
    trending_headings: Selector,
    any_div: Selector,
    cover: Selector,
    manga_links: Selector,
    titles: Selector,
    genre_links: Selector,
    status: Selector,
    description: Selector,
    detail_cover: Selector,
    chapter_links: Selector,
    page_images: Selector,
    next_links: Selector,
}

impl Selectors {
    fn parse(css: &str) -> Result<Selector, SourceError> {
        Selector::parse(css)
            .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
    }

    fn new() -> Result<Self, SourceError> {
        Ok(Self {
            cards: Self::parse(".grid > div:not([class])")?,
            trending_headings: Self::parse("h4")?,
            any_div: Self::parse("div")?,
            cover: Self::parse("img")?,
            manga_links: Self::parse("a[href^='/manga/']")?,
            titles: Self::parse("div.line-clamp-2")?,
            genre_links: Self::parse("a[href*=genre]")?,
            status: Self::parse(
                "div.container > div:first-child > div:last-child > div:nth-child(3) > div:nth-child(2) > div",
            )?,
            description: Self::parse(
                "div.container > div:first-child > div:last-child > div:nth-child(2) > p",
            )?,
            detail_cover: Self::parse("div.container > div:first-child > div:first-child > img")?,
            chapter_links: Self::parse("#chapters > div > a")?,
            page_images: Self::parse("picture img")?,
            next_links: Self::parse("a.btn.btn-sm")?,
        })
    }
}

pub struct MangaPill {
    info: SourceInfo,
    net: Net,
}

fn has_class(element: ElementRef<'_>, class: &str) -> bool {
    element.value().classes().any(|name| name == class)
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if !(0x20..0x7f).contains(&byte) || b" \"'<>#&=".contains(&byte) {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

fn select_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn option_value(options: &'static [(&'static str, &'static str)], state: usize) -> &'static str {
    options.get(state).map_or("", |(_, value)| *value)
}

fn included_genres(filters: &[FilterChange]) -> Vec<&'static str> {
    let mut states = vec![TriState::Ignore; GENRES.len()];
    for change in filters
        .iter()
        .filter(|change| change.position == GENRE_POSITION)
    {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        let Some(state) = inner.tri_state else {
            continue;
        };
        if let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = states.get_mut(index)
        {
            *slot = state;
        }
    }
    GENRES
        .iter()
        .zip(states)
        .filter(|(_, state)| *state == TriState::Include)
        .map(|(genre, _)| *genre)
        .collect()
}

fn search_url(page: i32, query: &str, status: &str, comic_type: &str, genres: &[&str]) -> String {
    let mut url = format!("{BASE_URL}/search?page={page}&q={}", encode_query(query));
    url.push_str("&status=");
    url.push_str(&encode_query(status));
    url.push_str("&type=");
    url.push_str(&encode_query(comic_type));
    for genre in genres {
        url.push_str("&genre=");
        url.push_str(&encode_query(genre));
    }
    url
}

impl MangaPill {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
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

fn card_to_manga(
    element: ElementRef<'_>,
    base: &Url,
    selectors: &Selectors,
) -> Result<SManga, SourceError> {
    let thumbnail_url = element
        .select(&selectors.cover)
        .next()
        .ok_or_else(|| SourceError::Other("Missing cover image".to_owned()))?
        .attr("data-src")
        .unwrap_or_default()
        .to_owned();
    let link = element
        .select(&selectors.manga_links)
        .next()
        .ok_or_else(|| SourceError::Other("Missing manga link".to_owned()))?;
    let title = element
        .select(&selectors.titles)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("Missing manga title".to_owned()))?;
    Ok(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(title),
        thumbnail_url: Some(thumbnail_url),
        ..SManga::default()
    })
}

fn parse_cards(
    root: &scraper::ElementRef<'_>,
    base: &Url,
    selectors: &Selectors,
) -> Result<Vec<SManga>, SourceError> {
    root.select(&selectors.cards)
        .map(|element| card_to_manga(element, base, selectors))
        .collect()
}

fn trending_cards(
    document: &Html,
    base: &Url,
    selectors: &Selectors,
) -> Result<Vec<SManga>, SourceError> {
    let mut mangas = Vec::new();
    for container in document.select(&selectors.any_div) {
        let trending = container
            .select(&selectors.trending_headings)
            .any(|heading| jsoup_text(heading).to_lowercase().contains("trending"));
        if !trending {
            continue;
        }
        for grid in container
            .children()
            .filter_map(ElementRef::wrap)
            .filter(|child| has_class(*child, "grid"))
        {
            mangas.extend(parse_cards(&grid, base, selectors)?);
        }
    }
    Ok(mangas)
}

fn status_value(text: &str) -> i32 {
    let lower = text.to_lowercase();
    if lower.contains("publishing") {
        1
    } else if lower.contains("finished") {
        2
    } else {
        0
    }
}

#[async_trait]
impl Source for MangaPill {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "NOTE: Ignored if using text search!".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Type".to_owned(),
                values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Group {
                name: "Genres".to_owned(),
                filters: GENRES
                    .iter()
                    .map(|genre| Filter::TriState {
                        name: (*genre).to_owned(),
                        default: TriState::Ignore,
                    })
                    .collect(),
            },
        ])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: ext_common::api::PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let selectors = Selectors::new()?;
        let (document, base) = self.get_document(&format!("{BASE_URL}/")).await?;
        Ok(MangasPage {
            mangas: trending_cards(&document, &base, &selectors)?,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let selectors = Selectors::new()?;
        let (document, base) = self.get_document(&format!("{BASE_URL}/chapters")).await?;
        Ok(MangasPage {
            mangas: parse_cards(&document.root_element(), &base, &selectors)?,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let status = option_value(STATUSES, select_state(filters, STATUS_POSITION));
        let comic_type = option_value(TYPES, select_state(filters, TYPE_POSITION));
        let genres = included_genres(filters);
        let url = search_url(page, query, status, comic_type, &genres);
        let selectors = Selectors::new()?;
        let (document, base) = self.get_document(&url).await?;
        let mangas = parse_cards(&document.root_element(), &base, &selectors)?;
        Ok(MangasPage {
            mangas,
            has_next_page: document.select(&selectors.next_links).next().is_some(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let selectors = Selectors::new()?;
        let (document, base) = self
            .get_document(&format!("{BASE_URL}{}", manga.url))
            .await?;

        let genre = document
            .select(&selectors.genre_links)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", ");
        let status = status_value(&elements_text(document.select(&selectors.status)));
        let description = elements_text(document.select(&selectors.description));
        let thumbnail_url = document
            .select(&selectors.detail_cover)
            .next()
            .ok_or_else(|| SourceError::Other("Missing cover image".to_owned()))?
            .attr("data-src")
            .unwrap_or_default()
            .to_owned();

        let mut details = SManga {
            title: manga.title.clone(),
            author: Some(String::new()),
            artist: Some(String::new()),
            genre: Some(genre),
            status,
            description: Some(description),
            thumbnail_url: Some(thumbnail_url),
            ..SManga::default()
        };

        details.initialized = true;

        let chapters = document
            .select(&selectors.chapter_links)
            .map(|element| SChapter {
                url: strip_domain(&abs_url(&base, element, "href")),
                name: jsoup_text(element),
                date_upload: 0,
                ..SChapter::default()
            })
            .collect();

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
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let selectors = Selectors::new()?;
        let (document, _) = self
            .get_document(&format!("{BASE_URL}{}", chapter.url))
            .await?;
        Ok(document
            .select(&selectors.page_images)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.attr("data-src").unwrap_or_default().to_owned()),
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
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))?;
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
    fn search_urls_keep_the_filter_order() {
        assert_eq!(
            search_url(1, "love", "", "", &[]),
            "https://mangapill.com/search?page=1&q=love&status=&type="
        );
        assert_eq!(
            search_url(1, "", "on hiatus", "", &[]),
            "https://mangapill.com/search?page=1&q=&status=on%20hiatus&type="
        );
        assert_eq!(
            search_url(1, "a b", "publishing", "manga", &["Sci-Fi"]),
            "https://mangapill.com/search?page=1&q=a%20b&status=publishing&type=manga&genre=Sci-Fi"
        );
    }

    #[test]
    fn status_text_maps_to_source_values() {
        assert_eq!(status_value("publishing"), 1);
        assert_eq!(status_value("finished"), 2);
        assert_eq!(status_value("on hiatus"), 0);
        assert_eq!(status_value(""), 0);
    }

    #[test]
    fn genre_states_only_include_marked_genres() {
        let change = |position: i32, state: TriState| FilterChange {
            position: GENRE_POSITION,
            group_change: Some(Box::new(FilterChange {
                position,
                tri_state: Some(state),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        assert_eq!(included_genres(&[]), Vec::<&str>::new());
        assert_eq!(
            included_genres(&[change(0, TriState::Include)]),
            vec!["Action"]
        );
        assert_eq!(
            included_genres(&[
                change(0, TriState::Include),
                change(1, TriState::Exclude),
                change(2, TriState::Include),
            ]),
            vec!["Action", "Cars"]
        );
    }
}
