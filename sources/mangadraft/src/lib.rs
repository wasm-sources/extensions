mod date;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_french_date;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.mangadraft.com";
const NAME: &str = "MangaDraft";
const SOURCE_ID: i64 = 6_866_320_578_550_428_692;
const PAGE_SIZE: usize = 20;

static WINDOW_PROJECT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?s)window\.project\s*=\s*(\{.*?\})\s*;").ok());

const SORT: &[(&str, &str)] = &[
    ("Likes", "likes"),
    ("Comments", "comments"),
    ("Views", "views"),
    ("Name", "name"),
];
const TYPE: &[(&str, &str)] = &[
    ("All", "all"),
    ("Manga-Comics", "bd.manga"),
    ("Webtoons", "webtoons"),
    ("Light Novels", "novels"),
    ("ArtBooks", "artbooks"),
];
const ORDER: &[(&str, &str)] = &[
    ("All", "all"),
    ("Popularity", "popular"),
    ("Trending", "trending"),
    ("Recently Released", "news"),
];
const SECTION: &[(&str, &str)] = &[
    ("All", ""),
    ("Neoville", "neoville"),
    ("Original", "original"),
    ("Indepolis", "indepolis"),
    ("Recently Released", "news"),
];
const GENRE: &[(&str, &str)] = &[
    ("All", ""),
    ("Action", "action"),
    ("Adventure", "Adventure"),
    ("BL", "boys-love-yaoi"),
    ("Drama", "drama"),
    ("Geek", "geek"),
    ("Yuri", "girls-love-yuri"),
    ("Historic", "historic"),
    ("Horror", "horror"),
    ("Humor", "humor"),
    ("Teens", "teens"),
    ("Thriller", "thriller"),
    ("Psychological", "psychological"),
    ("Romance", "romance"),
    ("Fantasy", "fantasy"),
    ("Sport", "sport"),
    ("Super-hero", "super-hero"),
    ("Slice-of-life", "slice-of-life"),
    ("Western", "western"),
];
const FORMAT: &[(&str, &str)] = &[("All", ""), ("Series", "serie"), ("One-Shot", "oneshot")];
const LANGUAGE: &[(&str, &str)] = &[
    ("All", ""),
    ("Deutsch", "de"),
    ("English", "en"),
    ("Spanish", "es"),
    ("French", "fr"),
    ("Italian", "it"),
    ("Polski", "pl"),
    ("Portuguese", "pt"),
    ("Suomen kieli", "fi"),
    ("Japanese", "jp"),
];
const STATUS: &[(&str, &str)] = &[
    ("All", ""),
    ("In Progress", "0"),
    ("Completed", "1"),
    ("On Break", "2"),
];

pub struct MangaDraft {
    info: SourceInfo,
    net: Net,
}

#[derive(Deserialize)]
struct CatalogResponse {
    #[serde(default)]
    data: Vec<CatalogProject>,
}

#[derive(Deserialize)]
struct CatalogProject {
    name: String,
    avatar: Option<String>,
    genres: Option<String>,
    description: Option<String>,
    url: String,
}

#[derive(Deserialize)]
struct Project {
    name: String,
    description: String,
    #[serde(default)]
    genres: Vec<Genre>,
    #[serde(rename = "project_status_id")]
    status_id: Option<i32>,
}

#[derive(Deserialize)]
struct Genre {
    name: String,
}

#[derive(Deserialize)]
struct PageDto {
    id: i64,
    number: i32,
    url: String,
}

impl MangaDraft {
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

    async fn document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = parse_html(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn catalog(&self, url: String) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let parsed: CatalogResponse = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid catalog: {error}")))?;
        let mangas: Vec<SManga> = parsed.data.iter().map(catalog_manga).collect();
        Ok(MangasPage {
            has_next_page: mangas.len() >= PAGE_SIZE,
            mangas,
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

#[async_trait]
impl Source for MangaDraft {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let select = |name: &str, values: &[(&str, &str)]| Filter::Select {
            name: name.to_owned(),
            values: values
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        };
        Ok(vec![
            select("Sort", SORT),
            select("Type", TYPE),
            select("Order", ORDER),
            select("Section", SECTION),
            select("Genre", GENRE),
            select("Format", FORMAT),
            select("Language", LANGUAGE),
            select("Status", STATUS),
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
        self.catalog(format!(
            "{BASE_URL}/api/catalog/projects?order=popular&type=all&page={page}&number={PAGE_SIZE}"
        ))
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalog(format!(
            "{BASE_URL}/api/catalog/projects?order=news&type=all&page={page}&number={PAGE_SIZE}"
        ))
        .await
    }

    async fn search(
        &self,
        page: i32,
        _query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let type_ = selected(filters, 1, TYPE);
        let order = selected(filters, 2, ORDER);
        let section = selected(filters, 3, SECTION);
        let genre = selected(filters, 4, GENRE);
        let format = selected(filters, 5, FORMAT);
        let language = selected(filters, 6, LANGUAGE);
        let status = selected(filters, 7, STATUS);
        let sort = selected(filters, 0, SORT);
        self.catalog(format!(
            "{BASE_URL}/api/catalog/projects?type={type_}&order={order}&section={section}&genre={genre}&format={format}&language={language}&status={status}&order_all={sort}&page={page}&number={PAGE_SIZE}"
        ))
        .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.document(format!("{BASE_URL}{}", manga.url)).await?;
        let details = parse_details(&doc)?;
        let chapters = parse_chapters(&doc, &base)?;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter.url.clone()))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let first_page = if chapter.url.contains("c.") {
            let response = self
                .net
                .send(Request::get(chapter.url.clone()))
                .await?
                .success()?;
            last_path_number(&response.url)
        } else {
            last_path_number(&chapter.url)
        };
        let url = format!(
            "{BASE_URL}/api/reader/listPages?first_page={first_page}&grouped_by_category=true"
        );
        let response = self.net.send(Request::get(url)).await?.success()?;
        let categories: BTreeMap<String, Vec<PageDto>> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid page list: {error}")))?;
        let page_id = first_page.parse::<i64>().unwrap_or_default();
        let pages = categories
            .values()
            .find(|pages| pages.iter().any(|page| page.id == page_id))
            .ok_or_else(|| SourceError::Other("first page not found".to_owned()))?;
        Ok(pages
            .iter()
            .map(|page| {
                let url = format!("{}?size=full", page.url);
                Page {
                    index: page.number,
                    url: url.clone(),
                    image_url: Some(url),
                    music_key: None,
                }
            })
            .collect())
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn parse_html(html: &str) -> Html {
    let flattened = html
        .replace("<template", "<div")
        .replace("</template>", "</div>");
    Html::parse_document(&flattened)
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn text_of(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn elements_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements.map(text_of).collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
        .map_or_default(|url| url.to_string())
}

fn path_without_domain(url: &str) -> String {
    Url::parse(url).map_or_else(|_| url.to_owned(), |parsed| parsed.path().to_owned())
}

fn last_path_number(url: &str) -> String {
    url.rsplit('/')
        .next()
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_digit)
        .collect()
}

fn selected(
    filters: &[FilterChange],
    position: i32,
    options: &'static [(&'static str, &'static str)],
) -> &'static str {
    let state = filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or_default();
    options.get(state).map_or("", |(_, value)| *value)
}

fn catalog_manga(project: &CatalogProject) -> SManga {
    SManga {
        url: path_without_domain(&project.url),
        title: Some(project.name.clone()),
        thumbnail_url: project.avatar.clone(),
        description: project.description.clone(),
        genre: project.genres.clone(),
        ..SManga::default()
    }
}

fn parse_details(doc: &Html) -> Result<SManga, SourceError> {
    let script_selector = selector("script")?;
    let script = doc
        .select(&script_selector)
        .find(|element| {
            element
                .text()
                .collect::<String>()
                .to_lowercase()
                .contains("window.project")
        })
        .ok_or_else(|| SourceError::Other("Unable to find project script".to_owned()))?;
    let data: String = script.text().collect();
    let project_json = WINDOW_PROJECT_RE
        .as_ref()
        .and_then(|regex| regex.captures(&data))
        .and_then(|captures| captures.get(1))
        .ok_or_else(|| SourceError::Other("window.project not found".to_owned()))?;
    let project: Project = serde_json::from_str(project_json.as_str())
        .map_err(|error| SourceError::Other(format!("invalid project: {error}")))?;

    let author_selector = selector("[title=Auteur]")?;
    let artist_selector = selector("[title=créateur]")?;
    Ok(SManga {
        title: Some(project.name.clone()),
        description: Some(project.description.clone()),
        author: Some(elements_text(doc.select(&author_selector))),
        artist: Some(elements_text(doc.select(&artist_selector))),
        genre: Some(
            project
                .genres
                .iter()
                .map(|genre| genre.name.clone())
                .collect::<Vec<_>>()
                .join(", "),
        ),
        status: parse_status(project.status_id),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_status(status: Option<i32>) -> i32 {
    match status {
        Some(0) => 1,
        Some(1) => 2,
        Some(2) => 6,
        _ => 0,
    }
}

fn chapter_from_element(
    element: ElementRef<'_>,
    index: i32,
    base: &Url,
) -> Result<SChapter, SourceError> {
    let group = element
        .select(&selector(r".group-hover\:text-secondary")?)
        .next()
        .map_or_default(text_of);
    let mut name = format!("{index}.0. {group}");
    let mut date_upload = 0;
    if let Some(date_text) = element
        .select(&selector("div>span")?)
        .next()
        .map(text_of)
        .filter(|text| !text.trim().is_empty())
    {
        let prefix_len = name
            .split(date_text.as_str())
            .next()
            .unwrap_or_default()
            .len();
        name.truncate(prefix_len);
        date_upload = parse_french_date(&date_text);
    }
    Ok(SChapter {
        url: abs_url(base, element, "href"),
        name,
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "SChapter.chapter_number is f32 (ADR-010)"
        )]
        chapter_number: index as f32,
        scanlator: None,
        date_upload,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let anchor_selector = selector("div.mt-7 div a")?;
    let image_selector = selector("img")?;
    let elements: Vec<ElementRef<'_>> = doc
        .select(&anchor_selector)
        .filter(|element| element.select(&image_selector).next().is_none())
        .collect();
    let first_element = elements
        .first()
        .ok_or_else(|| SourceError::Other("no chapters found".to_owned()))?;
    let is_not_one_shot = first_element
        .attr("href")
        .unwrap_or_default()
        .contains("c.");
    if !is_not_one_shot {
        return Ok(vec![chapter_from_element(*first_element, 0, base)?]);
    }
    elements
        .iter()
        .enumerate()
        .rev()
        .map(|(index, element)| {
            let index = i32::try_from(index).unwrap_or(i32::MAX);
            chapter_from_element(*element, index, base)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_urls_strip_the_domain() {
        assert_eq!(
            path_without_domain("https://www.mangadraft.com/manga/dragon-ball-kakumei"),
            "/manga/dragon-ball-kakumei"
        );
        assert_eq!(path_without_domain("/manga/x"), "/manga/x");
    }

    #[test]
    fn reads_the_trailing_number_of_a_reader_url() {
        assert_eq!(
            last_path_number("https://www.mangadraft.com/reader/x/982881?y=1"),
            "9828811"
        );
        assert_eq!(
            last_path_number("https://www.mangadraft.com/reader/dragon-ball-kakumei/982881"),
            "982881"
        );
    }

    #[test]
    fn maps_project_statuses() {
        assert_eq!(parse_status(Some(0)), 1);
        assert_eq!(parse_status(Some(1)), 2);
        assert_eq!(parse_status(Some(2)), 6);
        assert_eq!(parse_status(None), 0);
    }

    #[test]
    fn select_filters_fall_back_to_the_first_option() {
        let changes = [FilterChange {
            position: 0,
            select_state: Some(3),
            ..FilterChange::default()
        }];
        assert_eq!(selected(&changes, 0, SORT), "name");
        assert_eq!(selected(&changes, 1, TYPE), "all");
    }
}
