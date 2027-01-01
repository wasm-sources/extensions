#[cfg(target_arch = "wasm32")]
mod wasm;

mod unpacker;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{NaiveDate, NaiveTime};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::unpacker::unpack;
use ext_common::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.mangahome.com";
const SOURCE_ID: i64 = 933_332_296_024_902_732;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const LICENSED: i32 = 3;
const HOST_OFFSET_MS: i64 = 7 * 3600 * 1000;

const LIST_FILTER: &[(&str, &str)] = &[
    ("All", "directory"),
    ("Ongoing", "ongoing"),
    ("New", "new"),
    ("Completed", "completed"),
];

const SORTS: &[(&str, &str)] = &[
    ("Views", ""),
    ("A-Z", "name.az"),
    ("Top rated", "rating.za"),
    ("Update time", "last_chapter_time.za"),
];

const TYPES: &[(&str, &str)] = &[
    ("Any", ""),
    ("Japanese Manga", "manga"),
    ("Korean Manhwa", "manhwa"),
    ("Chinese Manhua", "manhua"),
];

const RELEASED_METHODS: &[(&str, &str)] = &[("In", "eq"), ("Before", "lt"), ("After", "gt")];

const RATING_METHODS: &[(&str, &str)] = &[("Is", "eq"), ("Less than", "lt"), ("More than", "gt")];

const STARS: &[(&str, &str)] = &[
    ("Any", ""),
    ("No star", "0"),
    ("1 star", "1"),
    ("2 stars", "2"),
    ("3 stars", "3"),
    ("4 stars", "4"),
    ("5 stars", "5"),
];

const COMPLETED_FILTER: &[(&str, &str)] = &[("Either", ""), ("Yes", "1"), ("No", "0")];

struct Layout {
    list: usize,
    sort: usize,
    kind: usize,
    author: usize,
    artist: usize,
    genre: Option<usize>,
    released_method: usize,
    released: usize,
    rating_method: usize,
    stars: usize,
    completed: usize,
}

impl Layout {
    fn new(has_genres: bool) -> Self {
        let offset = usize::from(has_genres);
        Self {
            list: 1,
            sort: 2,
            kind: 4,
            author: 5,
            artist: 6,
            genre: has_genres.then_some(7),
            released_method: 7 + offset,
            released: 8 + offset,
            rating_method: 9 + offset,
            stars: 10 + offset,
            completed: 11 + offset,
        }
    }
}

#[derive(Clone)]
struct Genre {
    name: String,
    value: String,
}

enum Target {
    List(String),
    Search(Vec<(String, String)>),
}

pub struct MangaHome {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<Genre>>>,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn regex(pattern: &str) -> Result<Regex, SourceError> {
    Regex::new(pattern)
        .map_err(|error| SourceError::Other(format!("invalid regex {pattern}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn whole_own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some("\n"),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.lines().map(str::trim).collect::<Vec<_>>().join("\n")
}

fn own_text_contains(element: ElementRef<'_>, needle: &str) -> bool {
    own_text(element).to_lowercase().contains(needle)
}

fn paragraph_with_label<'a>(
    parent: ElementRef<'a>,
    label: &str,
    direct_span: bool,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    let paragraphs = selector("p")?;
    let spans = selector("span")?;
    Ok(parent.select(&paragraphs).find(|paragraph| {
        paragraph.select(&spans).any(|span| {
            own_text_contains(span, label)
                && (!direct_span
                    || span.parent().and_then(ElementRef::wrap).map(|el| el.id())
                        == Some(paragraph.id()))
        })
    }))
}

fn links_in(parent: Option<ElementRef<'_>>) -> Result<Option<String>, SourceError> {
    let Some(parent) = parent else {
        return Ok(None);
    };
    let links = selector("a")?;
    let text = parent
        .select(&links)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    Ok(Some(text).filter(|text| !text.is_empty()))
}

fn is_licensed(doc: &Html) -> Result<bool, SourceError> {
    let divs = selector("div")?;
    Ok(doc
        .select(&divs)
        .any(|div| own_text_contains(div, "has been licensed")))
}

fn attr_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => {
            base.join(value).map_or_else(|_| String::new(), Into::into)
        }
        _ => String::new(),
    }
}

fn change_at(changes: &[FilterChange], position: usize) -> Option<&FilterChange> {
    let position = i32::try_from(position).unwrap_or(i32::MAX);
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
}

fn select_state(changes: &[FilterChange], position: usize) -> usize {
    change_at(changes, position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn selected<'a>(changes: &[FilterChange], position: usize, options: &[(&str, &'a str)]) -> &'a str {
    options
        .get(select_state(changes, position))
        .or_else(|| options.first())
        .map_or("", |(_, value)| *value)
}

fn text_state(changes: &[FilterChange], position: usize) -> &str {
    change_at(changes, position)
        .and_then(|change| change.text_state.as_deref())
        .unwrap_or("")
}

fn tri_state(changes: &[FilterChange], position: usize, item: usize) -> TriState {
    change_at(changes, position)
        .and_then(|change| change.group_change.as_deref())
        .filter(|child| usize::try_from(child.position).ok() == Some(item))
        .and_then(|child| child.tri_state)
        .unwrap_or(TriState::Ignore)
}

fn select_filter(name: &str, options: &[(&str, &str)], default: i32) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default,
    }
}

fn build_filters(genres: Option<&[Genre]>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Header {
            name: "Without search text or the filters below, browse by list and sort".to_owned(),
        },
        select_filter("List", LIST_FILTER, 0),
        select_filter("Sort", SORTS, 0),
        Filter::Separator {
            name: String::new(),
        },
        select_filter("Type", TYPES, 0),
        Filter::Text {
            name: "Author".to_owned(),
            default: String::new(),
        },
        Filter::Text {
            name: "Artist".to_owned(),
            default: String::new(),
        },
    ];
    if let Some(genres) = genres.filter(|genres| !genres.is_empty()) {
        filters.push(Filter::Group {
            name: "Genres".to_owned(),
            filters: genres
                .iter()
                .map(|genre| Filter::TriState {
                    name: genre.name.clone(),
                    default: TriState::Ignore,
                })
                .collect(),
        });
    }
    filters.extend([
        select_filter("Released", RELEASED_METHODS, 0),
        Filter::Text {
            name: "Year".to_owned(),
            default: String::new(),
        },
        select_filter("Rating", RATING_METHODS, 0),
        select_filter("Stars", STARS, 0),
        select_filter("Completed series", COMPLETED_FILTER, 0),
    ]);
    filters
}

fn genre_values(genres: &[Genre], changes: &[FilterChange], position: usize) -> (String, String) {
    let mut included = Vec::new();
    let mut excluded = Vec::new();
    for (index, genre) in genres.iter().enumerate() {
        match tri_state(changes, position, index) {
            TriState::Include => included.push(genre.value.clone()),
            TriState::Exclude => excluded.push(genre.value.clone()),
            TriState::Ignore => {}
        }
    }
    (included.join(","), excluded.join(","))
}

fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%b %d,%Y") else {
        return 0;
    };
    date.and_time(NaiveTime::MIN)
        .and_utc()
        .timestamp_millis()
        .saturating_sub(HOST_OFFSET_MS)
}

fn details(doc: &Html, base: &Url, mut manga: SManga) -> Result<SManga, SourceError> {
    let detail = doc
        .select(&selector(".manga-detail")?)
        .next()
        .ok_or_else(|| SourceError::Other("Series not found".to_owned()))?;
    let info = detail
        .select(&selector(".detail-info")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing detail info".to_owned()))?;
    let middle = detail
        .select(&selector(".manga-detailmiddle")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing detail middle".to_owned()))?;
    let heading = detail
        .select(&selector("h1")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    manga.title = Some(jsoup_text(heading));
    manga.thumbnail_url = detail
        .select(&selector("img.detail-cover")?)
        .next()
        .map(|image| attr_url(base, image, "src"));
    manga.author = links_in(paragraph_with_label(info, "author", false)?)?;
    manga.artist = links_in(paragraph_with_label(info, "artist", false)?)?;
    let links = selector("a")?;
    manga.genres = paragraph_with_label(middle, "genre", false)?
        .into_iter()
        .flat_map(|p| p.select(&links))
        .map(jsoup_text)
        .collect();
    manga.status = if is_licensed(doc)? {
        LICENSED
    } else {
        match paragraph_with_label(info, "status", false)?
            .map_or_else(String::new, own_text)
            .to_lowercase()
            .as_str()
        {
            "ongoing" => ONGOING,
            "completed" => COMPLETED,
            _ => 0,
        }
    };
    let votes = info
        .select(&selector(".count-number")?)
        .next()
        .map(jsoup_text)
        .and_then(|text| {
            regex(r"^\((\d+) Votes\)$")
                .ok()?
                .captures(&text)?
                .get(1)?
                .as_str()
                .parse::<i64>()
                .ok()
        });
    let rank = paragraph_with_label(info, "rank", false)?
        .map(own_text)
        .and_then(|text| text.trim().parse::<i32>().ok());
    let rating = info
        .select(&selector(".score-number")?)
        .next()
        .map(jsoup_text)
        .and_then(|text| text.parse::<f64>().ok())
        .filter(|_| votes.is_some());
    let summary = middle
        .select(&selector("p.hide.mobile-none")?)
        .next()
        .map(whole_own_text);
    let alt_titles = paragraph_with_label(middle, "alternative name", true)?
        .map_or_else(Vec::new, |paragraph| {
            own_text(paragraph).split(';').map(str::to_owned).collect()
        });
    let mut markdown = MarkdownDescription::default();
    manga.rating = rating.and_then(|value| {
        ext_common::metadata::rating_from_scale(
            value,
            5.0,
            votes.and_then(|count| i32::try_from(count).ok()),
        )
    });
    manga.alt_titles = alt_titles;
    if let Some(rank) = rank {
        markdown.info(&format!("Rank #{rank}"));
    }
    if let Some(summary) = summary {
        markdown.description_text(&summary);
    }
    manga.description = markdown.build();
    Ok(manga)
}

impl MangaHome {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaHome".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangaHome ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
        }
    }

    fn cached_genres(&self) -> Option<Vec<Genre>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    fn store_genres(&self, genres: Vec<Genre>) {
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres);
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((doc, base))
    }

    async fn manga_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let posts = selector("ul.manga-list .post")?;
        let title_links = selector("p.title a")?;
        let images = selector("img")?;
        let mut mangas = Vec::new();
        for post in doc.select(&posts) {
            let Some(link) = post.select(&title_links).next() else {
                return Err(SourceError::Other("missing title link".to_owned()));
            };
            let href = attr_url(&base, link, "href");
            let parsed = Url::parse(&href)
                .map_err(|error| SourceError::Other(format!("invalid manga url: {error}")))?;
            let slug = parsed
                .path_segments()
                .and_then(|mut segments| segments.nth(1))
                .map(str::to_owned);
            let Some(slug) = slug.filter(|slug| !slug.is_empty()) else {
                return Err(SourceError::Other("missing manga path".to_owned()));
            };
            let text = jsoup_text(link);
            let title = if text.ends_with("...") {
                link.attr("title")
                    .map(str::trim)
                    .filter(|title| !title.is_empty())
                    .ok_or_else(|| SourceError::Other("missing full title".to_owned()))?
                    .to_owned()
            } else {
                text
            };
            mangas.push(SManga {
                url: slug,
                title: Some(title),
                thumbnail_url: post
                    .select(&images)
                    .next()
                    .map(|image| attr_url(&base, image, "src")),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&selector(".page-nav a.next")?).next().is_some(),
        })
    }

    async fn genres(&self) -> Vec<Genre> {
        if let Some(genres) = self.cached_genres() {
            return genres;
        }
        let Ok(genres) = self.load_genres().await else {
            return Vec::new();
        };
        self.store_genres(genres.clone());
        genres
    }

    async fn load_genres(&self) -> Result<Vec<Genre>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/directory")).await?;
        let entries = selector(".filter-list li")?;
        let labels = selector("label")?;
        let links = selector("a[title]")?;
        let mut genres = Vec::new();
        for entry in doc.select(&entries) {
            if !entry
                .select(&labels)
                .any(|label| own_text_contains(label, "genres"))
            {
                continue;
            }
            for link in entry.select(&links) {
                let Some(value) =
                    Url::parse(&attr_url(&base, link, "href"))
                        .ok()
                        .and_then(|parsed| {
                            parsed
                                .path_segments()
                                .and_then(|mut segments| segments.next())
                                .filter(|value| !value.is_empty())
                                .map(str::to_owned)
                        })
                else {
                    continue;
                };
                genres.push(Genre {
                    name: link.attr("title").map_or_else(String::new, str::to_owned),
                    value,
                });
            }
        }
        Ok(genres)
    }

    fn search_target(
        page: i32,
        query: &str,
        changes: &[FilterChange],
        layout: &Layout,
        genres: &[Genre],
    ) -> Target {
        let searching = !query.trim().is_empty()
            || select_state(changes, layout.kind) != 0
            || select_state(changes, layout.stars) != 0
            || select_state(changes, layout.completed) != 0
            || !text_state(changes, layout.author).is_empty()
            || !text_state(changes, layout.artist).is_empty()
            || !text_state(changes, layout.released).is_empty()
            || layout.genre.is_some_and(|position| {
                genres
                    .iter()
                    .enumerate()
                    .any(|(index, _)| tri_state(changes, position, index) != TriState::Ignore)
            });
        if !searching {
            let list = selected(changes, layout.list, LIST_FILTER);
            let sort = selected(changes, layout.sort, SORTS);
            let mut url = format!("{BASE_URL}/{list}/{page}.htm");
            if !sort.is_empty() {
                url.push('?');
                url.push_str(sort);
            }
            return Target::List(url);
        }
        let mut params = vec![
            ("page".to_owned(), page.to_string()),
            ("name_method".to_owned(), "cw".to_owned()),
            ("name".to_owned(), query.to_owned()),
            (
                "type".to_owned(),
                selected(changes, layout.kind, TYPES).to_owned(),
            ),
            ("author_method".to_owned(), "cw".to_owned()),
            (
                "author".to_owned(),
                text_state(changes, layout.author).to_owned(),
            ),
            ("artist_method".to_owned(), "cw".to_owned()),
            (
                "artist".to_owned(),
                text_state(changes, layout.artist).to_owned(),
            ),
        ];
        if let Some(position) = layout.genre {
            let (included, excluded) = genre_values(genres, changes, position);
            params.push(("ingenres".to_owned(), included));
            params.push(("exgenres".to_owned(), excluded));
        }
        params.push((
            "released_method".to_owned(),
            selected(changes, layout.released_method, RELEASED_METHODS).to_owned(),
        ));
        params.push((
            "released".to_owned(),
            text_state(changes, layout.released).to_owned(),
        ));
        params.push((
            "rating_method".to_owned(),
            selected(changes, layout.rating_method, RATING_METHODS).to_owned(),
        ));
        params.push((
            "rating".to_owned(),
            selected(changes, layout.stars, STARS).to_owned(),
        ));
        params.push((
            "is_completed".to_owned(),
            selected(changes, layout.completed, COMPLETED_FILTER).to_owned(),
        ));
        params.push(("advopts".to_owned(), "1".to_owned()));
        Target::Search(params)
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base_host = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?
            .host_str()
            .map_or_else(String::new, |host| {
                host.trim_start_matches("www.").to_owned()
            });
        let host = url.host_str().map_or_else(String::new, |host| {
            host.trim_start_matches("www.")
                .trim_start_matches("m.")
                .to_owned()
        });
        if host != base_host {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, |segments| {
            segments.filter(|segment| !segment.is_empty()).collect()
        });
        let Some(slug) = segments
            .get(1)
            .filter(|_| segments.first() == Some(&"manga"))
        else {
            return Ok(None);
        };
        let manga = SManga {
            url: (*slug).to_owned(),
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }

    fn chapter_list(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let rows = selector("ul.detail-chlist > li")?;
        let links = selector("a")?;
        let labels = selector("span.pc-none")?;
        let volumes = selector("span.vol")?;
        let times = selector("span.time")?;
        let chapter_number = regex(r"^c(\d+(?:\.\d+)?)$")?;
        let mut chapters = Vec::new();
        for row in doc.select(&rows) {
            let Some(link) = row.select(&links).next() else {
                return Err(SourceError::Other("missing chapter link".to_owned()));
            };
            let path: Vec<String> = Url::parse(&attr_url(base, link, "href"))
                .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?
                .path_segments()
                .map_or_else(Vec::new, |segments| {
                    segments
                        .skip(1)
                        .filter(|segment| !segment.is_empty())
                        .map(str::to_owned)
                        .collect()
                });
            let Some(last) = path.last() else {
                continue;
            };
            let number_str = chapter_number
                .captures(last)
                .and_then(|found| found.get(1))
                .map(|found| found.as_str());
            let number = number_str.and_then(|value| value.parse::<f32>().ok());
            let number_17 = number_str
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite())
                .map(ext_common::metadata::chapter_number_string);
            let label = link
                .select(&labels)
                .next()
                .map(jsoup_text)
                .filter(|text| text != "Ch");
            let volume = row
                .select(&volumes)
                .next()
                .map(own_text)
                .filter(|text| !text.is_empty());
            let name = [label, volume]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" - ");
            let date = row.select(&times).next().map(jsoup_text).map_or(0, |text| {
                let tail = text
                    .split_once("day ")
                    .map_or(text.as_str(), |(_, rest)| rest);
                parse_date(tail)
            });
            chapters.push(SChapter {
                url: path.join("/"),
                name: if name.is_empty() {
                    "Ch 0".to_owned()
                } else {
                    name
                },
                chapter_number: number.unwrap_or(-1.0),
                number: number_17,
                date_upload: date,
                ..SChapter::default()
            });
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

#[async_trait]
impl Source for MangaHome {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(build_filters(Some(&genres)));
        }
        if let Ok(genres) = self.load_genres().await {
            self.store_genres(genres);
        }
        let mut filters = build_filters(None);
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        Ok(filters)
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(&format!("{BASE_URL}/directory/{page}.htm"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(&format!("{BASE_URL}/latest/{page}.html"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let manga = self.manga_by_url(&url).await?;
            return Ok(MangasPage {
                mangas: manga.into_iter().collect(),
                has_next_page: false,
            });
        }
        let genres = self.genres().await;
        let layout = Layout::new(!genres.is_empty());
        match Self::search_target(page, query, changes, &layout, &genres) {
            Target::List(url) => self.manga_list(&url).await,
            Target::Search(params) => {
                let mut url = Url::parse(&format!("{BASE_URL}/search"))
                    .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
                {
                    let mut pairs = url.query_pairs_mut();
                    for (key, value) in &params {
                        pairs.append_pair(key, value);
                    }
                }
                self.manga_list(url.as_str()).await
            }
        }
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}/manga/{}", manga.url))
            .await?;
        let mut manga = details(&doc, &base, manga)?;
        manga.initialized = true;
        let chapters = Self::chapter_list(&doc, &base)?;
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
            manga.map(|manga| format!("{BASE_URL}/manga/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/manga/{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{BASE_URL}/manga/{}", chapter.url);
        let (doc, _) = self.get_doc(&chapter_url).await?;
        if is_licensed(&doc)? {
            return Ok(Vec::new());
        }
        let scripts = selector("script")?;
        let script = doc
            .select(&scripts)
            .find(|script| script.text().collect::<String>().contains("var chapter_id"))
            .map(|script| script.text().collect::<String>())
            .ok_or_else(|| SourceError::Other("missing chapter script".to_owned()))?;
        let chapter_id = regex(r"var chapter_id\s*=\s*(\d+)")?
            .captures(&script)
            .and_then(|found| found.get(1))
            .map(|found| found.as_str().to_owned())
            .ok_or_else(|| SourceError::Other("missing chapter id".to_owned()))?;
        let image_count = regex(r"var imagecount\s*=\s*(\d+)")?
            .captures(&script)
            .and_then(|found| found.get(1))
            .and_then(|found| found.as_str().parse::<usize>().ok())
            .ok_or_else(|| SourceError::Other("missing image count".to_owned()))?;
        let base = Url::parse(&chapter_url)
            .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
        let mut pages = Vec::new();
        for index in 0..image_count {
            let mut url = base.clone();
            if let Ok(mut segments) = url.path_segments_mut() {
                segments.pop_if_empty();
                segments.push("chapterfun.ashx");
            }
            url.query_pairs_mut()
                .append_pair("cid", &chapter_id)
                .append_pair("page", &(index + 1).to_string())
                .append_pair("key", "");
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: url.to_string(),
                image_url: None,
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let response = self
            .net
            .send(Request::get(page.url.clone()).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        let script = unpack(&response.text());
        let host = regex(r#"var pix="([^"]+)""#)?
            .captures(&script)
            .and_then(|found| found.get(1))
            .map(|found| found.as_str().to_owned())
            .ok_or_else(|| SourceError::Other("Image host not found".to_owned()))?;
        let path = regex(r#"var pvalue=\["([^"]+)""#)?
            .captures(&script)
            .and_then(|found| found.get(1))
            .map(|found| found.as_str().to_owned())
            .ok_or_else(|| SourceError::Other("Image path not found".to_owned()))?;
        Ok(format!("https:{host}{path}"))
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
    fn builds_the_cold_filter_list_without_genres() {
        let filters = build_filters(None);
        assert_eq!(filters.len(), 12);
        assert!(matches!(filters.first().unwrap(), Filter::Header { .. }));
        assert!(matches!(filters.get(3).unwrap(), Filter::Separator { .. }));
        assert!(matches!(filters.get(2).unwrap(), Filter::Select { name, .. } if name == "Sort"));
        let layout = Layout::new(false);
        assert_eq!((layout.list, layout.sort, layout.completed), (1, 2, 11));
    }

    #[test]
    fn keeps_the_genre_group_between_the_text_and_released_filters() {
        let genres = vec![Genre {
            name: "Action".to_owned(),
            value: "action".to_owned(),
        }];
        let filters = build_filters(Some(&genres));
        assert_eq!(filters.len(), 13);
        assert!(matches!(filters.get(7).unwrap(), Filter::Group { name, .. } if name == "Genres"));
        let layout = Layout::new(true);
        assert_eq!((layout.genre, layout.released_method), (Some(7), 8));
        assert_eq!(layout.completed, 12);
    }

    #[test]
    fn browses_by_list_when_nothing_is_typed() {
        let layout = Layout::new(false);
        let changes = vec![FilterChange {
            position: 1,
            select_state: Some(2),
            ..FilterChange::default()
        }];
        match MangaHome::search_target(1, "", &changes, &layout, &[]) {
            Target::List(url) => assert_eq!(url, format!("{BASE_URL}/new/1.htm")),
            Target::Search(_) => panic!("expected a list url"),
        }
    }

    #[test]
    fn adds_the_sort_to_the_list_url() {
        let layout = Layout::new(false);
        let changes = vec![FilterChange {
            position: 2,
            select_state: Some(1),
            ..FilterChange::default()
        }];
        match MangaHome::search_target(3, "", &changes, &layout, &[]) {
            Target::List(url) => assert_eq!(url, format!("{BASE_URL}/directory/3.htm?name.az")),
            Target::Search(_) => panic!("expected a list url"),
        }
    }

    #[test]
    fn switches_to_the_search_endpoint_for_typed_text() {
        let layout = Layout::new(false);
        let Target::Search(params) = MangaHome::search_target(1, "love", &[], &layout, &[]) else {
            panic!("expected search parameters");
        };
        let keys: Vec<&str> = params.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                "page",
                "name_method",
                "name",
                "type",
                "author_method",
                "author",
                "artist_method",
                "artist",
                "released_method",
                "released",
                "rating_method",
                "rating",
                "is_completed",
                "advopts"
            ]
        );
        assert_eq!(params.get(2).unwrap().1, "love");
        assert_eq!(params.get(13).unwrap().1, "1");
    }

    #[test]
    fn adds_the_genre_parameters_only_when_the_group_exists() {
        let genres = vec![Genre {
            name: "Action".to_owned(),
            value: "action".to_owned(),
        }];
        let Target::Search(params) =
            MangaHome::search_target(1, "love", &[], &Layout::new(true), &genres)
        else {
            panic!("expected search parameters");
        };
        assert!(
            params
                .iter()
                .any(|(key, value)| key == "ingenres" && value.is_empty())
        );
        assert!(params.iter().any(|(key, _)| key == "exgenres"));
    }

    #[test]
    fn joins_the_selected_genres() {
        let genres = vec![
            Genre {
                name: "Action".to_owned(),
                value: "action".to_owned(),
            },
            Genre {
                name: "Comedy".to_owned(),
                value: "comedy".to_owned(),
            },
        ];
        let changes = vec![FilterChange {
            position: 7,
            group_change: Some(Box::new(FilterChange {
                position: 0,
                tri_state: Some(TriState::Include),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }];
        assert_eq!(
            genre_values(&genres, &changes, 7),
            ("action".to_owned(), String::new())
        );
    }

    #[test]
    fn parses_the_chapter_date() {
        assert_eq!(parse_date("Jan 19,2009"), 1_232_298_000_000);
        assert_eq!(parse_date("nope"), 0);
    }
}
