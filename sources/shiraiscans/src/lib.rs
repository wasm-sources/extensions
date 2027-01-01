#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://shiraixis.space";
const SOURCE_ID: i64 = 8_366_859_060_427_643_716;

const GENRES: &[(&str, &str)] = &[
    ("Todos", "todos"),
    ("Adulto", "Adulto"),
    ("Aventura", "Aventura"),
    ("Comédia", "Comédia"),
    ("Conto", "Conto"),
    ("Drama", "Drama"),
    ("Fantasia", "Fantasia"),
    ("Histórico", "Histórico"),
    ("Magia", "Magia"),
    ("Mistério", "Mistério"),
    ("Reencarnação", "Reencarnação"),
    ("Romance", "Romance"),
    ("Shoujo", "Shoujo"),
    ("Sobrenatural", "Sobrenatural"),
    ("Tragédia", "Tragédia"),
    ("Traição", "Traição"),
    ("Viagem no tempo", "Viagem no tempo"),
    ("Vingança", "Vingança"),
];

#[derive(Deserialize)]
struct PageDto {
    url: String,
}

pub struct ShiraiScans {
    info: SourceInfo,
    net: Net,
}

impl ShiraiScans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Shirai Scans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Shirai Scans ({})", lang.to_uppercase()),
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

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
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

pub fn resolve_url(base: &Url, value: &str) -> String {
    if value.starts_with("//") {
        return format!("{}:{value}", base.scheme());
    }
    base.join(value).map_or_default(Into::into)
}

fn doc_base_url(document: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(base_sel) = Selector::parse("base[href]")
        && let Some(base) = document.select(&base_sel).next()
        && let Some(href) = base.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => resolve_url(base, value),
        _ => String::new(),
    }
}

fn format_date(text: &str) -> i64 {
    NaiveDate::parse_from_str(text.trim(), "%d/%m/%Y")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

fn card_url(onclick: &str) -> String {
    let href = onclick
        .split_once("href='")
        .map_or(onclick, |(_, rest)| rest)
        .split('\'')
        .next()
        .unwrap_or_default();
    format!("/{href}")
}

fn card_manga(
    element: ElementRef<'_>,
    base: &Url,
    title_css: &str,
    cover_css: &str,
) -> Result<SManga, SourceError> {
    let title = element
        .select(&selector(title_css)?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other(format!("missing {title_css}")))?;
    let thumbnail_url = element
        .select(&selector(cover_css)?)
        .next()
        .map(|cover| abs_url(base, cover, "src"));
    Ok(SManga {
        url: card_url(element.attr("onclick").unwrap_or_default()),
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    })
}

fn last_span_of(document: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let lines = selector(".info-linha")?;
    let last = selector("span:last-child")?;
    let needle = label.to_lowercase();
    Ok(document
        .select(&lines)
        .find(|line| jsoup_text(*line).to_lowercase().contains(&needle))
        .and_then(|line| line.select(&last).next())
        .map(jsoup_text))
}

fn apply_details(manga: &mut SManga, document: &Html, base: &Url) -> Result<(), SourceError> {
    let title = document
        .select(&selector(".obra-titulo")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing .obra-titulo".to_owned()))?;
    manga.title = Some(title);
    manga.thumbnail_url = document
        .select(&selector(".obra-capa-grande")?)
        .next()
        .map(|cover| abs_url(base, cover, "src"));
    manga.author = last_span_of(document, "Autor")?.filter(|text| text != "?");
    manga.artist = last_span_of(document, "Artista")?.filter(|text| text != "?");
    manga.description = document
        .select(&selector(".obra-sinopse")?)
        .next()
        .map(jsoup_text);
    manga.genre = Some(
        document
            .select(&selector(".obra-generos .genero-badge")?)
            .map(|badge| jsoup_text(badge))
            .map(|text| text.strip_prefix('#').unwrap_or(&text).to_owned())
            .collect::<Vec<_>>()
            .join(", "),
    );
    manga.status = last_span_of(document, "Status")?
        .map(|text| text.to_lowercase())
        .and_then(|text| {
            if text.contains("lançamento") {
                Some(1)
            } else if text.contains("completo") {
                Some(2)
            } else if text.contains("hiato") {
                Some(6)
            } else {
                None
            }
        })
        .unwrap_or(0);
    manga.initialized = true;
    Ok(())
}

fn parse_chapters(document: &Html) -> Result<Vec<SChapter>, SourceError> {
    let items = selector(".lista-capitulos .capitulo-item")?;
    let title = selector(".capitulo-title")?;
    let date = selector(".capitulo-date")?;
    let mut chapters = Vec::new();
    for item in document.select(&items) {
        let name = item
            .select(&title)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing .capitulo-title".to_owned()))?;
        chapters.push(SChapter {
            url: format!("/{}", item.attr("href").unwrap_or_default()),
            name: name.replace("NOVO", "").trim().to_owned(),
            date_upload: item
                .select(&date)
                .next()
                .map(jsoup_text)
                .map_or(0, |text| format_date(&text)),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn selected_genre(filters: &[FilterChange]) -> &'static str {
    filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|index| GENRES.get(index))
        .map_or("todos", |genre| genre.1)
}

#[must_use]
pub fn encode_query_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(*byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[must_use]
pub fn search_url(page: i32, query: &str, genre: &str) -> String {
    let offset = (page - 1) * 15;
    format!(
        "{BASE_URL}/biblioteca.php?ajax=true&genero={}&q={}&offset={offset}",
        encode_query_component(genre),
        encode_query_component(query)
    )
}

#[async_trait]
impl Source for ShiraiScans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Gênero".to_owned(),
            values: GENRES.iter().map(|genre| genre.0.to_owned()).collect(),
            default: 0,
        }])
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
        self.search(page, "", &[]).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(&format!("{BASE_URL}/")).await?;
        let cards =
            selector("section.atualizacoes .manga-card, section#secao-atualizacoes .manga-card")?;
        let mut mangas = Vec::new();
        for card in document.select(&cards) {
            mangas.push(card_manga(card, &base, ".manga-title", ".manga-cover")?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genre = selected_genre(filters);
        let (document, base) = self.get_document(&search_url(page, query, genre)).await?;
        let cards = selector(".library-card")?;
        let mut mangas = Vec::new();
        for card in document.select(&cards) {
            mangas.push(card_manga(card, &base, ".library-title", ".library-cover")?);
        }
        Ok(MangasPage {
            has_next_page: mangas.len() == 15,
            mangas,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_document(&Self::manga_url(&manga)).await?;
        let mut details = SManga::default();
        apply_details(&mut details, &document, &base)?;
        Ok(MangaUpdate {
            manga: details,
            chapters: parse_chapters(&document)?,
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
        let (document, _base) = self.get_document(&Self::chapter_url(chapter)).await?;
        let scripts = selector("script")?;
        let script = document
            .select(&scripts)
            .map(|script| script.text().collect::<String>())
            .find(|text| text.to_lowercase().contains("pagesdata"))
            .ok_or_else(|| {
                SourceError::Other("Script com dados das páginas não encontrado".to_owned())
            })?;
        let json = script
            .split_once("const pagesData = ")
            .and_then(|(_, rest)| rest.split(';').next())
            .ok_or_else(|| SourceError::Other("missing pagesData".to_owned()))?;
        let pages: Vec<PageDto> = serde_json::from_str(json)
            .map_err(|error| SourceError::Other(format!("pagesData: {error}")))?;
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.url),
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
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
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
    fn query_components_use_utf8_percent_encoding() {
        assert_eq!(
            encode_query_component("Viagem no tempo"),
            "Viagem%20no%20tempo"
        );
        assert_eq!(encode_query_component("Comédia"), "Com%C3%A9dia");
        assert_eq!(encode_query_component("love"), "love");
    }

    #[test]
    fn search_urls_carry_the_genre_query_and_offset() {
        assert_eq!(
            search_url(1, "", "todos"),
            "https://shiraixis.space/biblioteca.php?ajax=true&genero=todos&q=&offset=0"
        );
        assert_eq!(
            search_url(2, "love", "Tragédia"),
            "https://shiraixis.space/biblioteca.php?ajax=true&genero=Trag%C3%A9dia&q=love&offset=15"
        );
    }

    #[test]
    fn card_urls_come_from_the_onclick_handler() {
        assert_eq!(
            card_url("window.location.href='obra.php?id=80'"),
            "/obra.php?id=80"
        );
        assert_eq!(
            card_url("location.href='obra.php?id=77'"),
            "/obra.php?id=77"
        );
    }

    #[test]
    fn dates_are_the_start_of_the_local_day() {
        let expected = Local
            .with_ymd_and_hms(2026, 12, 3, 0, 0, 0)
            .earliest()
            .map(|date| date.timestamp_millis());
        assert_eq!(Some(format_date("03/12/2026")), expected);
        assert_eq!(format_date("2026-12-03"), 0);
    }

    #[test]
    fn only_a_changed_select_value_picks_a_genre() {
        let change = |state| FilterChange {
            position: 0,
            select_state: Some(state),
            ..FilterChange::default()
        };
        assert_eq!(selected_genre(&[change(1)]), "Adulto");
        assert_eq!(selected_genre(&[change(0)]), "todos");
        assert_eq!(selected_genre(&[]), "todos");
    }
}
