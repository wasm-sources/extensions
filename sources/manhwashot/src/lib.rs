mod description;
mod html;
mod nextjs;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, base_url_of, jsoup_text, own_text, parse_selector};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manhwashot.lat";
const SOURCE_ID: i64 = 6_396_464_356_141_656_797;
const PREF_SHOW_LOCKED: &str = "pref_show_locked";
const FILTER_HINT: &str = "Pulse 'Restablecer' para cargar los filtros";

const LOCK_LEVELS: [&str; 3] = ["login", "vip", "pago"];

const TYPES: [(&str, Option<&str>); 5] = [
    ("Todos", None),
    ("+18", Some("adult")),
    ("BL", Some("bl")),
    ("Shoujo", Some("shoujo")),
    ("Manga", Some("manga")),
];

const STATUSES: [(&str, Option<&str>); 6] = [
    ("Cualquier estado", None),
    ("En emisión", Some("on-going")),
    ("Completado", Some("end")),
    ("En pausa", Some("on-hold")),
    ("Cancelado", Some("canceled")),
    ("Próximamente", Some("upcoming")),
];

#[derive(Deserialize)]
struct ChapterListDto {
    dates: std::collections::HashMap<String, i64>,
    levels: std::collections::HashMap<String, String>,
}

#[derive(Deserialize)]
struct ReaderDto {
    images: Vec<String>,
    locked: bool,
}

pub struct Manhwashot {
    info: SourceInfo,
    net: Net,
    show_locked: Mutex<bool>,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

fn full_size_cover(url: &str) -> String {
    let Ok(mut parsed) = Url::parse(url) else {
        return url.to_owned();
    };
    let mut has_f = false;
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (key, value) in parsed.query_pairs() {
        if key == "w" {
            continue;
        }
        if key == "f" {
            has_f = true;
            pairs.push((key.into_owned(), "webp".to_owned()));
        } else {
            pairs.push((key.into_owned(), value.into_owned()));
        }
    }
    if !has_f {
        pairs.push(("f".to_owned(), "webp".to_owned()));
    }
    parsed.set_query(None);
    if !pairs.is_empty() {
        parsed.query_pairs_mut().extend_pairs(pairs);
    }
    parsed.to_string()
}

fn option_value(state: usize, options: &[(&str, Option<&'static str>)]) -> Option<&'static str> {
    options.get(state).and_then(|(_, value)| *value)
}

fn status_of(value: &str) -> i32 {
    match value {
        "on-going" => 1,
        "end" => 2,
        "on-hold" => 6,
        "canceled" => 5,
        _ => 0,
    }
}

fn contains_text(el: scraper::ElementRef<'_>, needle: &str) -> bool {
    jsoup_text(el)
        .to_lowercase()
        .contains(&needle.to_lowercase())
}

impl Manhwashot {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let display_name = format!("ManhwaShot ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ManhwaShot".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            show_locked: Mutex::new(false),
            genres: Mutex::new(None),
        }
    }

    fn is_showing_locked(&self) -> bool {
        self.show_locked.lock().is_ok_and(|guard| *guard)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_SHOW_LOCKED.to_owned()),
            title: Some("Mostrar capítulos bloqueados".to_owned()),
            summary: Some("Muestra con 🔒 los capítulos para usuarios registrados o VIP. Se abren tras iniciar sesión en WebView con una cuenta que pueda leerlos.".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.is_showing_locked()),
            default: false,
        }]
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = base_url_of(&response.url)?;
        Ok((Html::parse_document(&response.text()), base))
    }

    fn build_filters(genres: Option<&[(String, String)]>) -> Vec<Filter> {
        let mut filters = vec![
            Filter::Select {
                name: "Tipo".to_owned(),
                values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Estado".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ];
        if let Some(genres) = genres {
            filters.push(Filter::Group {
                name: "Géneros".to_owned(),
                filters: genres
                    .iter()
                    .map(|(name, _)| Filter::CheckBox {
                        name: name.clone(),
                        default: false,
                    })
                    .collect(),
            });
        }
        filters
    }

    async fn load_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/explorar/")).await?;
        let selector = parse_selector("a.exp-genre")?;
        let mut genres = Vec::new();
        for link in doc.select(&selector) {
            let href = abs_url(&base, link, "href");
            let Ok(url) = Url::parse(&href) else {
                continue;
            };
            let Some((_, slug)) = url.query_pairs().find(|(key, _)| key == "genero") else {
                continue;
            };
            genres.push((jsoup_text(link), slug.into_owned()));
        }
        if genres.is_empty() {
            return Err(SourceError::Other("no genres".to_owned()));
        }
        Ok(genres)
    }

    fn cached_genres(&self) -> Option<Vec<(String, String)>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    fn selected_genres(&self, filters: &[FilterChange]) -> Option<String> {
        let cached = self.cached_genres()?;
        let mut selected: Vec<String> = Vec::new();
        for change in filters.iter().filter(|change| change.position == 2) {
            let Some(inner) = change.group_change.as_deref() else {
                continue;
            };
            if inner.check_box_state != Some(true) {
                continue;
            }
            let Ok(position) = usize::try_from(inner.position) else {
                continue;
            };
            if let Some((_, slug)) = cached.get(position) {
                selected.push(slug.clone());
            }
        }
        (!selected.is_empty()).then(|| selected.join(","))
    }

    fn search_url(&self, query: &str, filters: &[FilterChange]) -> Result<Url, SourceError> {
        let kind = option_value(
            filter_state(filters, 0),
            &TYPES
                .iter()
                .map(|(label, value)| (*label, *value))
                .collect::<Vec<_>>(),
        );
        let status = option_value(
            filter_state(filters, 1),
            &STATUSES
                .iter()
                .map(|(label, value)| (*label, *value))
                .collect::<Vec<_>>(),
        );
        let genres = self.selected_genres(filters);
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let path = match kind {
            Some(kind) => format!("/explorar/{kind}/"),
            None => "/explorar/".to_owned(),
        };
        url.set_path(&path);
        let mut params: Vec<(&str, String)> = Vec::new();
        if !query.trim().is_empty() {
            params.push(("q", query.trim().to_owned()));
        }
        if let Some(genres) = &genres {
            params.push(("genero", genres.clone()));
        }
        if let Some(status) = status {
            params.push(("estado", status.to_owned()));
        }
        if kind.is_none() && query.trim().is_empty() && genres.is_none() && status.is_none() {
            params.push(("ver", "todos".to_owned()));
        }
        if !params.is_empty() {
            url.query_pairs_mut().extend_pairs(params);
        }
        Ok(url)
    }

    async fn get_manga_list(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let page_url = build_page_url(url, page)?;
        let (doc, base) = self.get_doc(page_url.as_str()).await?;
        let card_selector = parse_selector(".series-grid .s-card")?;
        let link_selector = parse_selector("a.s-card-title")?;
        let title_selector = parse_selector(".s-card-title")?;
        let image_selector = parse_selector("img")?;
        let mut mangas = Vec::new();
        for card in doc.select(&card_selector) {
            let link = card.select(&link_selector).next().unwrap_or(card);
            let href = abs_url(&base, link, "href");
            let title = card
                .select(&title_selector)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
            mangas.push(SManga {
                url: strip_domain(&href),
                title: Some(title),
                thumbnail_url: card
                    .select(&image_selector)
                    .next()
                    .map(|image| full_size_cover(&abs_url(&base, image, "src"))),
                ..SManga::default()
            });
        }
        let pager_selector = parse_selector(".pager a.pager-btn")?;
        let has_next_page = doc
            .select(&pager_selector)
            .any(|button| contains_text(button, "Siguiente"));
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn parse_details(doc: &Html, base: &Url, path: &str) -> Result<SManga, SourceError> {
        let title = doc
            .select(&parse_selector("h1.series-title")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?;
        let mut genres = Vec::new();
        for genre in doc.select(&parse_selector(".series-genres a.genre-tag")?) {
            genres.push(jsoup_text(genre));
        }
        let status = doc
            .select(&parse_selector(".series-badges a[href*='estado=']")?)
            .next()
            .map(|badge| abs_url(base, badge, "href"))
            .and_then(|href| Url::parse(&href).ok())
            .and_then(|url| {
                url.query_pairs()
                    .find(|(key, _)| key == "estado")
                    .map(|(_, value)| value.into_owned())
            });
        let votes = doc
            .select(&parse_selector(".rate-meta")?)
            .next()
            .map_or(0, |meta| {
                own_text(meta)
                    .chars()
                    .filter(char::is_ascii_digit)
                    .collect::<String>()
                    .parse::<i64>()
                    .unwrap_or(0)
            });
        let rating = doc
            .select(&parse_selector(".rate-meta b")?)
            .next()
            .map(jsoup_text)
            .and_then(|text| text.trim().parse::<f64>().ok())
            .filter(|_| votes > 0);
        let alt_titles = doc
            .select(&parse_selector(".series-alt-titles")?)
            .next()
            .map_or_else(String::new, own_text);
        let alts: Vec<String> = alt_titles.split(" · ").map(str::to_owned).collect();

        let mut description = crate::description::MarkdownDescription::default();
        description.rating(rating, 5.0, Some(votes).filter(|votes| *votes > 0));
        let summary = doc
            .select(&parse_selector(".series-desc")?)
            .find(|element| element.attr("style").is_none());
        description.description_html(summary, base);
        description.alt_titles(&alts, "Títulos alternativos");

        Ok(SManga {
            url: path.to_owned(),
            title: Some(jsoup_text(title)),
            thumbnail_url: doc
                .select(&parse_selector(".series-cover img")?)
                .next()
                .map(|image| full_size_cover(&abs_url(base, image, "src"))),
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            status: status.as_deref().map_or(0, status_of),
            description: description.build(),
            initialized: true,
            ..SManga::default()
        })
    }

    fn parse_chapters(
        doc: &Html,
        base: &Url,
        data: &ChapterListDto,
        show_locked: bool,
    ) -> Result<Vec<SChapter>, SourceError> {
        let row_selector = parse_selector(".chapters-grid a.ch-row")?;
        if doc.select(&row_selector).next().is_none() {
            return Ok(Vec::new());
        }
        let number_selector = parse_selector(".ch-num")?;
        let mut chapters = Vec::new();
        for row in doc.select(&row_selector) {
            let href = abs_url(base, row, "href");
            let number = href
                .trim_end_matches('/')
                .rsplit_once("capitulo-")
                .map_or_else(|| href.clone(), |(_, rest)| rest.to_owned());
            let level = data
                .levels
                .get(&number)
                .filter(|level| LOCK_LEVELS.contains(&level.as_str()));
            if level.is_some() && !show_locked {
                continue;
            }
            let title = row
                .select(&number_selector)
                .next()
                .map(own_text)
                .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
            let name = match level.map(String::as_str) {
                None => title,
                Some("vip") => format!("🔒 {title} (VIP)"),
                Some("pago") => format!("🔒 {title} (VIP de pago)"),
                Some(_) => format!("🔒 {title}"),
            };
            chapters.push(SChapter {
                url: strip_domain(&href),
                name,
                chapter_number: number.parse::<f32>().unwrap_or(-1.0),
                date_upload: data.dates.get(&number).map_or(0, |seconds| seconds * 1000),
                ..SChapter::default()
            });
        }
        Ok(chapters)
    }

    fn nextjs_data<T: serde::de::DeserializeOwned>(doc: &Html, keys: &[&str]) -> Option<T> {
        let found = nextjs::extract_nextjs_html(&doc.html(), &|value: &Value| {
            value
                .as_object()
                .is_some_and(|map| keys.iter().all(|key| map.contains_key(*key)))
        })
        .ok()
        .flatten()?;
        serde_json::from_value(found).ok()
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

fn filter_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn build_page_url(url: &Url, page: i32) -> Result<Url, SourceError> {
    let mut path = String::new();
    for segment in url
        .path_segments()
        .into_iter()
        .flatten()
        .take_while(|segment| *segment != "page")
        .filter(|segment| !segment.is_empty())
    {
        path.push('/');
        path.push_str(segment);
    }
    if page > 1 {
        let _ = write!(path, "/page/{page}");
    }
    path.push('/');
    let mut out = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    out.set_path(&path);
    out.set_query(url.query().filter(|query| !query.is_empty()));
    Ok(out)
}

fn strip_domain(url: &str) -> String {
    let Some((_, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    match rest.find('/') {
        Some(index) => rest[index..].to_owned(),
        None => "/".to_owned(),
    }
}

#[async_trait]
impl Source for Manhwashot {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(Self::build_filters(Some(&genres)));
        }
        if let Ok(genres) = self.load_genres().await
            && let Ok(mut guard) = self.genres.lock()
        {
            *guard = Some(genres);
        }
        let mut out = Self::build_filters(None);
        if !out.is_empty() {
            out.push(Filter::Separator {
                name: String::new(),
            });
        }
        out.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        Ok(out)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(checked) = value
            && let Ok(mut guard) = self.show_locked.lock()
        {
            *guard = checked;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/ranking/")).await?;
        let panel_selector = parse_selector("div[role=tabpanel]")?;
        let panel = doc
            .select(&panel_selector)
            .next_back()
            .ok_or_else(|| SourceError::Other("missing ranking panel".to_owned()))?;
        let row_selector = parse_selector("a.trx-row")?;
        let name_selector = parse_selector(".trx-row-name")?;
        let image_selector = parse_selector("img")?;
        let mut mangas = Vec::new();
        for row in panel.select(&row_selector) {
            let title = row
                .select(&name_selector)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing row title".to_owned()))?;
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, row, "href")),
                title: Some(title),
                thumbnail_url: row
                    .select(&image_selector)
                    .next()
                    .map(|image| full_size_cover(&abs_url(&base, image, "src"))),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Url::parse(&format!("{BASE_URL}/ultimas-actualizaciones/"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        self.get_manga_list(&url, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = self.search_url(query, filters)?;
        self.get_manga_list(&url, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let details = Self::parse_details(&doc, &base, &manga.url)?;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: details,
                chapters,
            });
        }
        let data = Self::nextjs_data::<ChapterListDto>(&doc, &["dates", "levels"])
            .ok_or_else(|| SourceError::Other("missing chapter list data".to_owned()))?;
        let list = Self::parse_chapters(&doc, &base, &data, self.is_showing_locked())?;
        Ok(MangaUpdate {
            manga: details,
            chapters: list,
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
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE_URL}{}", chapter.url);
        let response = self
            .net
            .send(Request::get(&url).header("RSC", "1"))
            .await?
            .success()?;
        let content_type = response
            .header("content-type")
            .unwrap_or_default()
            .to_owned();
        let found = if content_type.contains("text/x-component") {
            nextjs::extract_nextjs_rsc(&response.text(), &|value: &Value| {
                value
                    .as_object()
                    .is_some_and(|map| map.contains_key("images") && map.contains_key("locked"))
            })
        } else {
            nextjs::extract_nextjs_html(&response.text(), &|value: &Value| {
                value
                    .as_object()
                    .is_some_and(|map| map.contains_key("images") && map.contains_key("locked"))
            })?
        };
        let Some(value) = found else {
            return Err(SourceError::Other("missing reader data".to_owned()));
        };
        let reader: ReaderDto = serde_json::from_value(value)
            .map_err(|error| SourceError::Other(format!("invalid reader data: {error}")))?;
        if reader.locked {
            return Ok(Vec::new());
        }
        Ok(reader
            .images
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _ = tx.send(100).await;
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
    fn page_urls_follow_the_listing_paths() {
        let listing = Url::parse("https://manhwashot.lat/ultimas-actualizaciones/").ok();
        assert_eq!(
            listing
                .and_then(|url| build_page_url(&url, 1).ok())
                .map(|url| url.to_string())
                .as_deref(),
            Some("https://manhwashot.lat/ultimas-actualizaciones/")
        );
        let search = Url::parse("https://manhwashot.lat/explorar/?q=love").ok();
        assert_eq!(
            search
                .and_then(|url| build_page_url(&url, 2).ok())
                .map(|url| url.to_string())
                .as_deref(),
            Some("https://manhwashot.lat/explorar/page/2/?q=love")
        );
    }

    #[test]
    fn covers_drop_the_width_and_ask_for_webp() {
        assert_eq!(
            full_size_cover("https://img.manhwashot.lat/img/a.gif?v=2&f=webp&w=240"),
            "https://img.manhwashot.lat/img/a.gif?v=2&f=webp"
        );
        assert_eq!(
            full_size_cover("https://img.manhwashot.lat/img/a.jpg?v=2"),
            "https://img.manhwashot.lat/img/a.jpg?v=2&f=webp"
        );
    }

    #[test]
    fn statuses_follow_the_site_labels() {
        assert_eq!(status_of("on-going"), 1);
        assert_eq!(status_of("end"), 2);
        assert_eq!(status_of("on-hold"), 6);
        assert_eq!(status_of("canceled"), 5);
        assert_eq!(status_of("other"), 0);
    }
}
