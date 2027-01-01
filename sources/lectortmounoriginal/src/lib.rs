#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{NaiveDate, NaiveTime};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;
use url::form_urlencoded;

use crate::dto::ArchiveFilterDto;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://lectortmo.vip";
const SOURCE_ID: i64 = 7_092_791_175_237_698_168;
const FILTER_HINT: &str = "Pulse 'Restablecer' para cargar los filtros";
const HOST_OFFSET_MS: i64 = 7 * 3600 * 1000;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const CANCELLED: i32 = 5;
const ON_HIATUS: i32 = 6;

const SORTS: &[(&str, &str)] = &[
    ("Más Recientes", "date"),
    ("Más Vistos", "views"),
    ("A – Z", "title"),
    ("Z – A", "title-desc"),
];

const TYPES: &[(&str, &str)] = &[
    ("Todos", ""),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
    ("Manhwa", "manhwa"),
    ("Novel", "novel"),
    ("Oel", "oel"),
    ("One Shot", "one-shot"),
];

const DEMOGRAPHICS: &[(&str, &str)] = &[
    ("Todas", ""),
    ("Shounen", "Shounen"),
    ("Shoujo", "Shoujo"),
    ("Seinen", "Seinen"),
    ("Josei", "Josei"),
    ("Kids", "Kids"),
];

const STATUSES: &[(&str, &str)] = &[
    ("Todos", ""),
    ("En Emisión", "currently publishing"),
    ("Finalizado", "finished"),
    ("En pausa", "on hiatus"),
    ("No publicado", "not yet published"),
    ("Descontinuado", "discontinued"),
];

#[derive(Clone)]
struct Genre {
    name: String,
    value: String,
}

pub struct LectorTmoUnoriginal {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<Genre>>>,
    nonce: Mutex<Option<String>>,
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

fn whole_text(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    for child in element.children() {
        match child.value() {
            scraper::Node::Text(text) => out.push_str(text),
            scraper::Node::Element(element) if element.name() == "br" => out.push('\n'),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => {
                if let Some(child) = ElementRef::wrap(child) {
                    out.push_str(&whole_text(child));
                }
            }
        }
    }
    out
}

fn attr_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => {
            base.join(value).map_or_else(|_| String::new(), Into::into)
        }
        _ => String::new(),
    }
}

fn direct_children<'a>(element: ElementRef<'a>, name: &str) -> Vec<ElementRef<'a>> {
    element
        .children()
        .filter_map(ElementRef::wrap)
        .filter(|child| child.value().name() == name)
        .collect()
}

fn base_url() -> Result<Url, SourceError> {
    Url::parse(BASE_URL).map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
}

fn change_at(changes: &[FilterChange], position: usize) -> Option<&FilterChange> {
    let position = i32::try_from(position).unwrap_or(i32::MAX);
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
}

fn select_state(changes: &[FilterChange], position: usize, default: usize) -> usize {
    change_at(changes, position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(default)
}

fn selected<'a>(
    changes: &[FilterChange],
    position: usize,
    default: usize,
    options: &[(&str, &'a str)],
) -> &'a str {
    options
        .get(select_state(changes, position, default))
        .map_or("", |(_, value)| *value)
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

fn genre_options(genres: &[Genre]) -> Vec<(&str, &str)> {
    let mut options = vec![("Todos", "")];
    options.extend(
        genres
            .iter()
            .map(|genre| (genre.name.as_str(), genre.value.as_str())),
    );
    options
}

fn build_filters(genres: Option<&[Genre]>) -> Vec<Filter> {
    let mut filters = vec![
        select_filter("Ordenar por", SORTS, 1),
        select_filter("Tipo", TYPES, 0),
    ];
    if let Some(genres) = genres.filter(|genres| !genres.is_empty()) {
        filters.push(Filter::Select {
            name: "Género".to_owned(),
            values: genre_options(genres)
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        });
    }
    filters.push(select_filter("Demografía", DEMOGRAPHICS, 0));
    filters.push(select_filter("Estado", STATUSES, 0));
    filters
}

fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%d/%m/%Y") else {
        return 0;
    };
    date.and_time(NaiveTime::MIN)
        .and_utc()
        .timestamp_millis()
        .saturating_sub(HOST_OFFSET_MS)
}

fn status_code(badge: &str) -> Option<i32> {
    match badge.to_lowercase().as_str() {
        "en emisión" => Some(ONGOING),
        "finalizado" => Some(COMPLETED),
        "en pausa" => Some(ON_HIATUS),
        "descontinuado" => Some(CANCELLED),
        "no publicado" => Some(0),
        _ => None,
    }
}

fn is_status(badge: &str) -> bool {
    status_code(badge).is_some()
}

fn find_title_div(main: ElementRef<'_>) -> Result<Option<ElementRef<'_>>, SourceError> {
    let divs = selector("div")?;
    let headings = selector("h1")?;
    Ok(main.select(&divs).find(|div| {
        div.select(&headings).any(|heading| {
            heading
                .parent()
                .and_then(ElementRef::wrap)
                .map(|el| el.id())
                == Some(div.id())
        })
    }))
}

fn next_element(element: ElementRef<'_>) -> Option<ElementRef<'_>> {
    let mut next = element.next_sibling();
    while let Some(node) = next {
        if let Some(sibling) = ElementRef::wrap(node) {
            return Some(sibling);
        }
        next = node.next_sibling();
    }
    None
}

fn followed_divs(element: ElementRef<'_>) -> Vec<ElementRef<'_>> {
    let mut out = Vec::new();
    let mut next = element.next_sibling();
    while let Some(node) = next {
        if let Some(sibling) = ElementRef::wrap(node)
            && sibling.value().name() == "div"
        {
            out.push(sibling);
        }
        next = node.next_sibling();
    }
    out
}

fn details(doc: &Html, base: &Url, mut manga: SManga) -> Result<SManga, SourceError> {
    let main = doc
        .select(&selector("main")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing main".to_owned()))?;
    let heading = main
        .select(&selector("h1")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    manga.title = Some(jsoup_text(heading));
    manga.thumbnail_url = main
        .select(&selector("section img")?)
        .next()
        .map(|image| attr_url(base, image, "src"));
    let badges: Vec<String> = find_title_div(main)?.map_or_else(Vec::new, |div| {
        direct_children(div, "div")
            .first()
            .map_or_else(Vec::new, |first| {
                direct_children(*first, "span")
                    .iter()
                    .map(|span| jsoup_text(*span))
                    .collect()
            })
    });
    manga.original_language = badges
        .first()
        .and_then(|v| ext_common::metadata::comic_type_language(v))
        .map(str::to_owned);
    manga.status = badges
        .iter()
        .find_map(|badge| status_code(badge))
        .unwrap_or(0);
    let mut genres: Vec<String> = badges
        .iter()
        .filter(|badge| !is_status(badge))
        .cloned()
        .collect();
    if let Some(title_div) = find_title_div(main)? {
        let links = selector("a[href*=\"/manga-genre/\"]")?;
        for sibling in followed_divs(title_div) {
            genres.extend(sibling.select(&links).map(jsoup_text));
        }
    }
    manga.genre = Some(genres.join(", "));
    let synopsis = main
        .select(&selector("h2")?)
        .find(|heading| jsoup_text(*heading).to_lowercase().contains("sinopsis"))
        .and_then(next_element);
    let synopsis = synopsis.filter(|sibling| sibling.value().name() == "div");
    let mut description = String::new();
    if let Some(container) = synopsis {
        let paragraphs = selector("p")?;
        let full = container.select(&selector("[data-syn-full]")?).next();
        let source = full.unwrap_or(container);
        let collected: Vec<String> = source
            .select(&paragraphs)
            .map(|paragraph| whole_text(paragraph).trim().to_owned())
            .collect();
        description = collected.join("\n\n");
    }
    if let Some(original) = main
        .select(&selector("h1 + p")?)
        .next()
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .filter(|text| Some(text) != manga.title.as_ref())
    {
        if !description.is_empty() {
            description.push_str("\n\n");
        }
        description.push_str("Título original: ");
        description.push_str(&original);
        manga.alt_titles = vec![original];
    }
    manga.description = Some(description).filter(|text| !text.is_empty());
    Ok(manga)
}

impl LectorTmoUnoriginal {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "LectorTMO (unoriginal)".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("LectorTMO (unoriginal) ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
            nonce: Mutex::new(None),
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

    fn cached_nonce(&self) -> Option<String> {
        self.nonce.lock().ok().and_then(|guard| guard.clone())
    }

    fn store_nonce(&self, nonce: String) {
        if let Ok(mut guard) = self.nonce.lock() {
            *guard = Some(nonce);
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((doc, base))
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
        let (doc, _) = self.get_doc(&format!("{BASE_URL}/manga/")).await?;
        let options = selector("#filter-genre option")?;
        Ok(doc
            .select(&options)
            .filter(|option| option.attr("value").is_some_and(|value| !value.is_empty()))
            .map(|option| Genre {
                name: jsoup_text(option),
                value: percent_decode(option.attr("value").unwrap_or_default()),
            })
            .collect())
    }

    async fn archive_nonce(&self, failed: Option<&str>) -> Result<String, SourceError> {
        if let Some(cached) = self.cached_nonce()
            && Some(cached.as_str()) != failed
        {
            return Ok(cached);
        }
        let (doc, _) = self.get_doc(&format!("{BASE_URL}/manga/")).await?;
        let scripts = selector("script")?;
        let script = doc
            .select(&scripts)
            .find(|script| script.text().collect::<String>().contains("MnArchive"))
            .map(|script| script.text().collect::<String>())
            .ok_or_else(|| SourceError::Other("missing archive nonce script".to_owned()))?;
        let nonce = regex(r#"nonce:\s*"(\w+)""#)?
            .captures(&script)
            .and_then(|found| found.get(1))
            .map(|found| found.as_str().to_owned())
            .ok_or_else(|| SourceError::Other("missing archive nonce".to_owned()))?;
        self.store_nonce(nonce.clone());
        Ok(nonce)
    }

    async fn post_archive(
        &self,
        nonce: &str,
        page: i32,
        params: &[(&str, String)],
    ) -> Result<ext_common::Response, SourceError> {
        let payload = {
            let mut body = form_urlencoded::Serializer::new(String::new());
            body.append_pair("action", "mn_archive_filter")
                .append_pair("nonce", nonce)
                .append_pair("paged", &page.to_string());
            for (key, value) in params {
                body.append_pair(key, value);
            }
            body.finish()
        };
        let request = Request::post(
            format!("{BASE_URL}/wp-admin/admin-ajax.php"),
            payload.into_bytes(),
        )
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("X-Requested-With", "XMLHttpRequest");
        self.net.send(request).await
    }

    async fn manga_list(
        &self,
        page: i32,
        params: &[(&str, String)],
    ) -> Result<MangasPage, SourceError> {
        let nonce = self.archive_nonce(None).await?;
        let response = self.post_archive(&nonce, page, params).await?;
        let response = if response.code == 403 {
            let fresh = self.archive_nonce(Some(&nonce)).await?;
            self.post_archive(&fresh, page, params).await?
        } else {
            response
        };
        let response = response.success()?;
        let parsed: ArchiveFilterDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json response: {error}")))?;
        let doc = Html::parse_fragment(&parsed.data.html);
        let base = base_url()?;
        let cards = selector("div.manga-card-wrapper > a.block")?;
        let titles = selector("h3.manga-title")?;
        let covers = selector(".manga-cover-wrap img")?;
        let mut mangas = Vec::new();
        for card in doc.select(&cards) {
            let href = attr_url(&base, card, "href");
            let parsed = Url::parse(&href)
                .map_err(|error| SourceError::Other(format!("invalid manga url: {error}")))?;
            let slug = parsed
                .path_segments()
                .and_then(|mut segments| segments.nth(1))
                .map(str::to_owned);
            let Some(slug) = slug.filter(|slug| !slug.is_empty()) else {
                return Err(SourceError::Other("missing manga slug".to_owned()));
            };
            let title = card
                .select(&titles)
                .next()
                .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
            mangas.push(SManga {
                url: slug,
                title: Some(jsoup_text(title)),
                thumbnail_url: card
                    .select(&covers)
                    .next()
                    .map(|cover| attr_url(&base, cover, "src")),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc
                .select(&selector("#manga-pagination a.next")?)
                .next()
                .is_some(),
        })
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base_host = base_url()?
            .host_str()
            .map_or_else(String::new, str::to_owned);
        if url.host_str() != Some(base_host.as_str()) {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        let Some(slug) = segments
            .get(1)
            .filter(|_| segments.first() == Some(&"manga"))
        else {
            return Ok(None);
        };
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/manga/{slug}/")).await?;
        let mut manga = details(&doc, &base, SManga::default())?;
        manga.url = slug.to_string();
        manga.initialized = true;
        Ok(Some(manga))
    }

    fn chapter_list(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let cards = selector("#mn-chapters-list a.chapter-card")?;
        let names = selector("span.font-bold")?;
        let mut chapters = Vec::new();
        for card in doc.select(&cards) {
            let href = attr_url(base, card, "href");
            let parsed = Url::parse(&href)
                .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
            let slug = parsed
                .path_segments()
                .and_then(|mut segments| segments.nth(1))
                .map(str::to_owned);
            let Some(slug) = slug.filter(|slug| !slug.is_empty()) else {
                continue;
            };
            let name = card
                .select(&names)
                .next()
                .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
            let date = direct_children(card, "div")
                .last()
                .map_or_else(String::new, |last| {
                    direct_children(*last, "span")
                        .first()
                        .map_or_else(String::new, |span| jsoup_text(*span))
                });
            chapters.push(SChapter {
                url: slug,
                name: jsoup_text(name),
                date_upload: parse_date(&date),
                ..SChapter::default()
            });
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

fn percent_decode(value: &str) -> String {
    form_urlencoded::parse(value.as_bytes())
        .next()
        .map_or_else(String::new, |(decoded, _)| decoded.into_owned())
}

#[async_trait]
impl Source for LectorTmoUnoriginal {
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
        self.manga_list(page, &[("orderby", "views".to_owned())])
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(page, &[("orderby", "date".to_owned())])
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
        let has_genres = !genres.is_empty();
        let genre_position = 2;
        let genre = if has_genres {
            let options = genre_options(&genres);
            selected(changes, genre_position, 0, &options).to_owned()
        } else {
            String::new()
        };
        let demographic = if has_genres {
            selected(changes, 3, 0, DEMOGRAPHICS)
        } else {
            selected(changes, 2, 0, DEMOGRAPHICS)
        };
        let status = if has_genres {
            selected(changes, 4, 0, STATUSES)
        } else {
            selected(changes, 3, 0, STATUSES)
        };
        let params = vec![
            ("search", query.trim().to_owned()),
            ("orderby", selected(changes, 0, 1, SORTS).to_owned()),
            ("media_type", selected(changes, 1, 0, TYPES).to_owned()),
            ("genre", genre),
            ("demographic", demographic.to_owned()),
            ("status", status.to_owned()),
        ];
        self.manga_list(page, &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}/manga/{}/", manga.url))
            .await?;
        let scanlator = doc
            .select(&selector("a[href^=\"/grupo/\"] p.font-bold")?)
            .next()
            .map(jsoup_text)
            .filter(|text| !text.is_empty());
        let mut chapters = Self::chapter_list(&doc, &base)?;
        for chapter in &mut chapters {
            chapter.scanlator.clone_from(&scanlator);
        }
        let mut manga = details(&doc, &base, manga)?;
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
            manga.map(|manga| format!("{BASE_URL}/manga/{}/", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/manga-chapter/{}/", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}/manga-chapter/{}/", chapter.url))
            .await?;
        let images = selector("main#reader-strip img")?;
        Ok(doc
            .select(&images)
            .enumerate()
            .map(|(index, image)| {
                let source = attr_url(&base, image, "data-src");
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(if source.is_empty() {
                        attr_url(&base, image, "src")
                    } else {
                        source
                    }),
                    music_key: None,
                }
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
    fn builds_the_filter_list_without_genres() {
        let filters = build_filters(None);
        assert_eq!(filters.len(), 4);
        assert!(
            matches!(filters.first().unwrap(), Filter::Select { name, default: 1, .. } if name == "Ordenar por")
        );
        assert!(matches!(filters.get(3).unwrap(), Filter::Select { name, .. } if name == "Estado"));
    }

    #[test]
    fn puts_the_genre_filter_after_the_type_filter() {
        let genres = vec![Genre {
            name: "Acción".to_owned(),
            value: "action".to_owned(),
        }];
        let filters = build_filters(Some(&genres));
        assert_eq!(filters.len(), 5);
        assert!(
            matches!(filters.get(2).unwrap(), Filter::Select { name, values, .. } if name == "Género" && *values.first().unwrap() == "Todos")
        );
    }

    #[test]
    fn defaults_the_sort_to_the_most_viewed() {
        let options = SORTS;
        assert_eq!(selected(&[], 0, 1, options), "views");
        let changes = vec![FilterChange {
            position: 0,
            select_state: Some(3),
            ..FilterChange::default()
        }];
        assert_eq!(selected(&changes, 0, 1, options), "title-desc");
    }

    #[test]
    fn parses_the_chapter_date_at_the_host_offset() {
        assert_eq!(parse_date("09/09/2026"), 1_788_886_800_000);
        assert_eq!(parse_date("bad"), 0);
    }

    #[test]
    fn maps_the_status_badges() {
        assert_eq!(status_code("En Emisión"), Some(1));
        assert_eq!(status_code("Finalizado"), Some(2));
        assert_eq!(status_code("En pausa"), Some(6));
        assert_eq!(status_code("Descontinuado"), Some(5));
        assert_eq!(status_code("No publicado"), Some(0));
        assert_eq!(status_code("Manhwa"), None);
    }

    #[test]
    fn decodes_percent_encoded_genre_values() {
        assert_eq!(percent_decode("action"), "action");
        assert_eq!(percent_decode("ciencia%20ficci%C3%B3n"), "ciencia ficción");
    }
}
