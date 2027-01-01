use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://ocecomic.com";

const SORT_LABELS: &[&str] = &["Latest", "Popular", "Older", "Newer"];
const SORT_VALUES: &[&str] = &["latest", "popular", "older", "newer"];
const GENRE_LABELS: &[&str] = &[
    "All",
    "Action",
    "Adventure",
    "Anthology",
    "Apocalyptic",
    "Children",
    "Comedy",
    "Crime",
    "Drama",
    "Dystopia",
    "Fantasy",
    "Game",
    "Heroine",
    "Historical",
    "Horror",
    "Kingdom",
    "Literature",
    "Mature",
    "Military",
    "Monster",
    "Mystery",
    "Mythology",
    "Occult",
    "Political",
    "Robot",
    "Romance",
    "Sci-Fi",
    "Slice of Life",
    "Space",
    "Spy",
    "Superhero",
    "Supernatural",
    "Suspense",
    "Thriller",
    "Vampire",
    "War",
    "Western",
    "Zombie",
];
const GENRE_VALUES: &[&str] = &[
    "all",
    "action",
    "adventure",
    "anthology",
    "apocalyptic",
    "children",
    "comedy",
    "crime",
    "drama",
    "dystopia",
    "fantasy",
    "game",
    "heroine",
    "historical",
    "horror",
    "kingdom",
    "literature",
    "mature",
    "military",
    "monster",
    "mystery",
    "mythology",
    "occult",
    "political",
    "robot",
    "romance",
    "sci-fi",
    "slice-of-life",
    "space",
    "spy",
    "superhero",
    "supernatural",
    "suspense",
    "thriller",
    "vampire",
    "war",
    "western",
    "zombie",
];

static NON_ALPHANUMERIC: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new("[^a-z0-9]+").ok());

pub struct OceComic {
    info: SourceInfo,
    net: Net,
}

impl OceComic {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = if lang == "en" {
            2_461_381_064_825_938_556
        } else {
            0
        };
        Self {
            info: SourceInfo {
                id,
                name: "OceComic".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("OceComic ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((doc, base))
    }

    fn list_url(section: &str, key: &str, sort: &str, page: i32) -> Result<String, SourceError> {
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
            .push(section)
            .push(key)
            .push(sort)
            .push("page")
            .push(&page.to_string());
        Ok(url.to_string())
    }

    async fn list_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url.clone()).await?;
        let mangas = select_all(&doc, ".items .item")?
            .into_iter()
            .filter_map(|item| manga_from_item(item, &base))
            .collect();
        let last_page = select_all(&doc, "select[name=page] option")?
            .last()
            .and_then(|option| option.attr("value"))
            .and_then(|value| value.parse::<i32>().ok())
            .unwrap_or(0);
        let current = Url::parse(&url)
            .ok()
            .and_then(|url| {
                url.path_segments()
                    .and_then(|mut segments| segments.next_back().map(str::to_owned))
            })
            .and_then(|last| last.parse::<i32>().ok())
            .unwrap_or(0);
        Ok(MangasPage {
            mangas,
            has_next_page: current < last_page,
        })
    }

    async fn manga_by_id(&self, id: &str) -> Result<Option<SManga>, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}/comic/{id}")).await?;
        if select_first(&doc, ".page.home")?.is_none() {
            return Ok(None);
        }
        let mut manga = manga_details(&doc, &base)?;
        id.clone_into(&mut manga.url);
        manga.initialized = true;
        Ok(Some(manga))
    }

    async fn mangas_by_url(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if strip_www(url.host_str()) != strip_www(base.host_str()) {
            return Ok(empty_page());
        }
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|segments| segments.filter(|segment| !segment.is_empty()).collect());
        let key = segments.get(1).copied();
        match segments.first().copied() {
            Some("comic") => match key {
                Some(key) if key.chars().all(|character| character.is_ascii_digit()) => {
                    Ok(single_page(self.manga_by_id(key).await?))
                }
                _ => {
                    self.list_page(Self::list_url(
                        "comic",
                        key.unwrap_or("all"),
                        segments.get(2).copied().unwrap_or("latest"),
                        page,
                    )?)
                    .await
                }
            },
            Some("search") => {
                let Some(key) = key else {
                    return Ok(empty_page());
                };
                self.list_page(Self::list_url(
                    "search",
                    key,
                    segments.get(2).copied().unwrap_or("latest"),
                    page,
                )?)
                .await
            }
            Some("series" | "writer") => {
                let (doc, base) = self.get_doc(url.to_string()).await?;
                let mangas = select_all(&doc, ".items .item")?
                    .into_iter()
                    .filter_map(|item| manga_from_item(item, &base))
                    .collect();
                Ok(MangasPage {
                    mangas,
                    has_next_page: false,
                })
            }
            Some("publisher") => self.publisher_comics(url, page).await,
            _ => Ok(empty_page()),
        }
    }

    async fn publisher_comics(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let (pages, first_page) = {
            let (doc, base) = self.get_doc(url.to_string()).await?;
            let pages = select_all(&doc, ".comic-pagin li")?.len();
            let first_page = if page == 1 {
                Some(
                    select_all(&doc, ".comic-list ul.item")?
                        .into_iter()
                        .filter_map(|item| manga_from_item(item, &base))
                        .collect::<Vec<_>>(),
                )
            } else {
                None
            };
            (pages, first_page)
        };
        let has_next_page = usize::try_from(page).unwrap_or(usize::MAX) < pages;
        if let Some(mangas) = first_page {
            return Ok(MangasPage {
                mangas,
                has_next_page,
            });
        }
        let publisher = url
            .path_segments()
            .and_then(|mut segments| segments.nth(1).map(str::to_owned))
            .unwrap_or_default();
        let rows_url = format!(
            "{BASE_URL}/assets/php/ajax.php?publisher=comic-pagin&publisid={publisher}&row={page}"
        );
        let response = self
            .net
            .send(
                Request::get(rows_url)
                    .header("X-Requested-With", "XMLHttpRequest")
                    .header("Referer", url.to_string()),
            )
            .await?
            .success()?;
        let rows = Html::parse_document(&response.text());
        let rows_base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: select_all(&rows, "ul.item")?
                .into_iter()
                .filter_map(|item| manga_from_item(item, &rows_base))
                .collect(),
            has_next_page,
        })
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

fn empty_page() -> MangasPage {
    MangasPage {
        mangas: Vec::new(),
        has_next_page: false,
    }
}

fn single_page(manga: Option<SManga>) -> MangasPage {
    MangasPage {
        mangas: manga.into_iter().collect(),
        has_next_page: false,
    }
}

fn strip_www(host: Option<&str>) -> Option<&str> {
    host.map(|host| host.strip_prefix("www.").unwrap_or(host))
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn select_first<'a>(doc: &'a Html, css: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let selector = selector(css)?;
    Ok(doc.select(&selector).next())
}

fn select_all<'a>(doc: &'a Html, css: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let selector = selector(css)?;
    Ok(doc.select(&selector).collect())
}

fn child_first<'a>(
    element: ElementRef<'a>,
    css: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    let selector = selector(css)?;
    Ok(element.select(&selector).next())
}

fn child_all<'a>(element: ElementRef<'a>, css: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let selector = selector(css)?;
    Ok(element.select(&selector).collect())
}

fn text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, name: &str) -> String {
    let raw = element.attr(name).map_or_default(str::trim);
    if raw.is_empty() {
        return String::new();
    }
    base.join(raw)
        .map_or_else(|_| String::new(), |url| url.to_string())
}

fn manga_from_item(item: ElementRef<'_>, base: &Url) -> Option<SManga> {
    let link = child_all(item, "a")
        .ok()?
        .into_iter()
        .find(|link| child_first(*link, "img").ok().flatten().is_some())?;
    let href = abs_url(base, link, "href");
    let path = Url::parse(&href).ok()?;
    let id = path.path_segments()?.nth(1)?.to_owned();
    let cover = child_first(link, "img").ok().flatten()?;
    let title = cover.attr("alt").unwrap_or_default().to_owned();
    let thumbnail = abs_url(base, cover, "src").replace("/cover-s.", "/cover.");
    Some(SManga {
        url: id,
        title: Some(title),
        thumbnail_url: Some(thumbnail),
        ..SManga::default()
    })
}

fn info_value<'a>(info: &HashMap<String, ElementRef<'a>>, key: &str) -> Option<ElementRef<'a>> {
    info.get(key).copied()
}

fn manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let home = select_first(doc, ".page.home")?.ok_or_else(null_pointer)?;
    let title = child_first(home, "h1")?.ok_or_else(null_pointer)?;
    let mut info = HashMap::new();
    for row in child_all(home, ".info ul")? {
        let label = child_first(row, "span")?.map(text);
        let value = child_all(row, "li")?.last().copied();
        if let (Some(label), Some(value)) = (label, value) {
            info.insert(label, value);
        }
    }
    let author = info_value(&info, "Writer").map(text);
    let genre = genre_list(&info);
    let thumbnail = child_first(home, "figure img")?.map(|image| abs_url(base, image, "src"));
    let description = description(home, &info)?;
    let extra_info = info_value(&info, "Publisher")
        .map(text)
        .filter(|value| !value.trim().is_empty())
        .map(|value| ext_common::api::ExtraInfo {
            label: "Publisher".to_owned(),
            value,
        })
        .into_iter()
        .collect();
    Ok(SManga {
        title: Some(text(title)),
        thumbnail_url: thumbnail,
        author,
        genre,
        description,
        extra_info,
        ..SManga::default()
    })
}

fn null_pointer() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
}

fn genre_list(info: &HashMap<String, ElementRef<'_>>) -> Option<String> {
    let mut seen = HashSet::new();
    let mut genres = Vec::new();
    for key in ["Theme", "Genre"] {
        if let Some(element) = info_value(info, key) {
            for link in child_all(element, "a").unwrap_or_default() {
                let name = text(link);
                if !name.is_empty() && seen.insert(name.clone()) {
                    genres.push(name);
                }
            }
        }
    }
    let joined = genres.join(", ");
    (!joined.is_empty()).then_some(joined)
}

fn description(
    home: ElementRef<'_>,
    info: &HashMap<String, ElementRef<'_>>,
) -> Result<Option<String>, SourceError> {
    let mut sections = Vec::new();
    if let Some(about) = child_first(home, ".about")? {
        let text = text(about).trim().to_owned();
        if !text.is_empty() {
            sections.push(text);
        }
    }
    if let Some(publisher) = info_value(info, "Publisher").map(text) {
        let publisher = publisher.trim();
        if !publisher.is_empty() {
            sections.push(format!("**Publisher:** {publisher}"));
        }
    }
    Ok((!sections.is_empty()).then(|| sections.join("\n\n")))
}

fn selected_state(filters: &[FilterChange], position: i32) -> i32 {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .unwrap_or(0)
}

fn sort_value(filters: &[FilterChange]) -> &'static str {
    let state = usize::try_from(selected_state(filters, 0)).unwrap_or(0);
    SORT_VALUES.get(state).copied().unwrap_or("latest")
}

fn genre_value(filters: &[FilterChange]) -> &'static str {
    let state = usize::try_from(selected_state(filters, 2)).unwrap_or(0);
    GENRE_VALUES.get(state).copied().unwrap_or("all")
}

fn search_words(query: &str) -> String {
    let lower = query.to_lowercase();
    let replaced = NON_ALPHANUMERIC.as_ref().map_or_else(
        || lower.clone(),
        |regex| regex.replace_all(&lower, "-").into_owned(),
    );
    replaced.trim_matches('-').to_owned()
}

#[async_trait]
impl Source for OceComic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort".to_owned(),
                values: SORT_LABELS
                    .iter()
                    .map(|label| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Header {
                name: "The genre is ignored when searching".to_owned(),
            },
            Filter::Select {
                name: "Genre".to_owned(),
                values: GENRE_LABELS
                    .iter()
                    .map(|label| (*label).to_owned())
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
        self.list_page(Self::list_url("comic", "all", "popular", page)?)
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list_page(Self::list_url("comic", "all", "latest", page)?)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query) {
            return self.mangas_by_url(&url, page).await;
        }
        let sort = sort_value(filters);
        if query.trim().is_empty() {
            let genre = genre_value(filters);
            return self
                .list_page(Self::list_url("comic", genre, sort, page)?)
                .await;
        }
        let words = search_words(query);
        if words.is_empty() {
            return Ok(empty_page());
        }
        self.list_page(Self::list_url("search", &words, sort, page)?)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self
            .get_doc(format!("{BASE_URL}/comic/{}", manga.url))
            .await?;
        let mut issues: Vec<SChapter> = select_all(&doc, ".issues a.issue-link")?
            .into_iter()
            .filter_map(|link| issue_chapter(link, &base))
            .collect();
        issues.reverse();
        let mut details = manga_details(&doc, &base)?;
        details.url.clone_from(&manga.url);
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: issues,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/comic/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/comic/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .get_doc(format!("{BASE_URL}/comic/{}", chapter.url))
            .await?;
        Ok(select_all(&doc, ".page.issue figure img")?
            .into_iter()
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn issue_chapter(link: ElementRef<'_>, base: &Url) -> Option<SChapter> {
    let href = abs_url(base, link, "href");
    let url = Url::parse(&href)
        .ok()?
        .path_segments()?
        .take(3)
        .skip(1)
        .collect::<Vec<_>>()
        .join("/");
    Some(SChapter {
        url,
        name: text(link),
        ..SChapter::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_words_are_hyphenated() {
        assert_eq!(search_words("Hello, World!"), "hello-world");
        assert_eq!(search_words("  love  "), "love");
        assert_eq!(search_words("!!!"), "");
    }

    #[test]
    fn list_urls_match_the_site_shape() {
        assert_eq!(
            OceComic::list_url("comic", "all", "popular", 2).unwrap(),
            "https://ocecomic.com/comic/all/popular/page/2"
        );
    }

    #[test]
    fn sort_and_genre_changes_pick_values() {
        assert_eq!(sort_value(&[]), "latest");
        assert_eq!(genre_value(&[]), "all");
        let sort = FilterChange {
            position: 0,
            select_state: Some(2),
            ..FilterChange::default()
        };
        assert_eq!(sort_value(&[sort]), "older");
        let genre = FilterChange {
            position: 2,
            select_state: Some(3),
            ..FilterChange::default()
        };
        assert_eq!(genre_value(&[genre]), "anthology");
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
