#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{Local, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://heavenmanga.com";
const SOURCE_ID: i64 = 1_872_740_333_369_520_717;
const CHAPTER_LIST_LIMIT: i32 = 10_000;

static PAGES_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"pUrl\s*=\s*(\[[\s\S]*?\])\s*;").ok());
static TRAILING_COMMA_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r",\s*(\}|\])").ok());
static CHAPTER_NUMBER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\d+(?:\.\d+)?").ok());

const GENRES: &[(&str, &str)] = &[
    ("<Seleccionar>", ""),
    ("Accion", "accion"),
    ("Adulto", "adulto"),
    ("Artes Marciales", "artes-marciales"),
    ("Acontesimientos de la Vida", "acontesimientos-de-la-vida"),
    ("Bakunyuu", "bakunyuu"),
    ("Gore", "gore"),
    ("Gender Bender", "gender-bender"),
    ("Humor", "humor"),
    ("Harem", "harem"),
    ("Hentai", "hentai"),
    ("Horror", "horror"),
    ("Historico", "historico"),
    ("Josei", "josei"),
    ("Loli", "loli"),
    ("Light", "light"),
    ("Lucha Libre", "lucha-libre"),
    ("Manga", "manga"),
    ("Mecha", "mecha"),
    ("Magia", "magia"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Mature", "mature"),
    ("Misterio", "misterio"),
    ("Mutantes", "mutantes"),
    ("Novela", "novela"),
    ("OneShot", "oneshot"),
    ("Psicologico", "psicologico"),
    ("Romance", "romance"),
    ("Recuentos de la vida", "recuentos-de-la-vida"),
    ("Smut", "smut"),
    ("Shojo", "shojo"),
    ("Shonen", "shonen"),
    ("Seinen", "seinen"),
    ("Shoujo", "shoujo"),
    ("Shounen", "shounen"),
    ("Suspenso", "suspenso"),
    ("School Life", "school-life"),
    ("SuperHeroes", "superheroes"),
    ("Supernatural", "supernatural"),
    ("Slice of Life", "slice-of-life"),
    ("Super Poderes", "super-poderes"),
    ("Torneo", "torneo"),
    ("Tragedia", "tragedia"),
    ("Transexual", "transexual"),
    ("Vampiros", "vampiros"),
    ("Violencia", "violencia"),
    ("Vida Pasadas", "vida-pasadas"),
    ("Vida Cotidiana", "vida-cotidiana"),
    ("Vida de Escuela", "vida-de-escuela"),
    ("Webtoon", "webtoon"),
    ("Yaoi", "yaoi"),
    ("Yuri", "yuri"),
    ("Sobrenatural", "sobrenatural"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Comedia", "comedia"),
    ("Aventura", "aventura"),
    ("Fantasia", "fantasia"),
    ("Demonios", "demonios"),
    ("Superpoderes", "superpoderes"),
    ("Deporte", "deporte"),
    ("Ciencia Ficcion", "ciencia-ficcion"),
    ("Supervivencia", "supervivencia"),
    ("Crimen", "crimen"),
    ("Reencarnación", "reencarnacion"),
    ("Género Bender", "genero-bender"),
    ("Apocaliptico", "apocaliptico"),
    ("Familia", "familia"),
    ("Militar", "militar"),
    ("Guerra", "guerra"),
    ("Realidad", "realidad"),
    ("Animación", "animacion"),
    ("Musica", "musica"),
    ("Samurái", "samurai"),
    ("Historia", "historia"),
    ("Thriller", "thriller"),
    ("Girls Love", "girls-love"),
    ("Zombies", "zombies"),
    ("Netorare", "netorare"),
    ("Boys Love", "boys-love"),
    ("Transmigración", "transmigracion"),
    ("Regresion", "regresion"),
    ("Harem Inverso", "harem-inverso"),
    ("Moderno", "moderno"),
    ("Sistema", "sistema"),
    ("Venganza", "venganza"),
    ("Amateur", "amateur"),
    ("Parodia", "parodia"),
    ("Matrimonio", "matrimonio"),
];

const ALPHABET: &[(&str, &str)] = &[
    ("<Seleccionar>", ""),
    ("Other", "Other"),
    ("A", "a"),
    ("B", "b"),
    ("C", "c"),
    ("D", "d"),
    ("E", "e"),
    ("F", "f"),
    ("G", "g"),
    ("H", "h"),
    ("I", "i"),
    ("J", "j"),
    ("K", "k"),
    ("L", "l"),
    ("M", "m"),
    ("N", "n"),
    ("O", "o"),
    ("P", "p"),
    ("Q", "q"),
    ("R", "r"),
    ("S", "s"),
    ("T", "t"),
    ("U", "u"),
    ("V", "v"),
    ("W", "w"),
    ("X", "x"),
    ("Y", "y"),
    ("Z", "z"),
    ("0-9", "0-9"),
];

const LISTS: &[(&str, &str)] = &[
    ("<Seleccionar>", ""),
    ("Lista Comis", "comic"),
    ("Lista Novelas", "novela"),
    ("Lista Adulto", "adulto"),
];

pub struct HeavenManga {
    info: SourceInfo,
    net: Net,
}

impl HeavenManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "HeavenManga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("HeavenManga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_document(&response.text());
        Ok((doc, base))
    }

    async fn fetch_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let (document, base) = self.get_doc(manga_url(manga)).await?;
        let summary = selector("div.tab-summary")?;
        let mut details = SManga {
            title: manga.title.clone(),
            initialized: true,
            ..SManga::default()
        };
        if let Some(info) = document.select(&summary).next() {
            let genres = selector("div.genres-content a")?;
            let texts: Vec<String> = info.select(&genres).map(jsoup_text).collect();
            details.genre = Some(texts.join(", "));
            let cover = selector("div.summary_image img")?;
            details.thumbnail_url = info
                .select(&cover)
                .next()
                .map(|element| abs_url(&base, element, "data-src"));
        }
        let paragraphs = selector("div.description-summary p")?;
        let texts: Vec<String> = document.select(&paragraphs).map(jsoup_text).collect();
        details.description = Some(texts.join(" "));
        Ok(details)
    }

    async fn fetch_chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let manga_url = format!("{BASE_URL}{}", manga.url);
        let mut url =
            Url::parse(&manga_url).map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("columns[0][data]", "number");
            pairs.append_pair("columns[0][orderable]", "true");
            pairs.append_pair("columns[1][data]", "created_at");
            pairs.append_pair("columns[1][searchable]", "true");
            pairs.append_pair("order[0][column]", "1");
            pairs.append_pair("order[0][dir]", "desc");
            pairs.append_pair("start", "0");
            pairs.append_pair("length", &CHAPTER_LIST_LIMIT.to_string());
        }
        let request = Request::get(url.to_string()).header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        let payload: PayloadChaptersDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let chapter_base = manga_url.strip_suffix('/').unwrap_or(&manga_url);
        let mut chapters: Vec<(f32, SChapter)> = payload
            .data
            .into_iter()
            .map(|dto| {
                let number = CHAPTER_NUMBER_RE
                    .as_ref()
                    .and_then(|regex| regex.find(&dto.slug))
                    .and_then(|found| found.as_str().parse::<f32>().ok())
                    .unwrap_or(0.0);
                let chapter = SChapter {
                    name: format!("Capítulo: {}", dto.slug),
                    url: without_domain(&format!("{chapter_base}/{}#{}", dto.slug, dto.id)),
                    date_upload: parse_datetime(dto.created_at.as_deref()),
                    ..SChapter::default()
                };
                (number, chapter)
            })
            .collect();
        chapters.sort_by(|left, right| {
            right
                .0
                .partial_cmp(&left.0)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Ok(chapters.into_iter().map(|(_, chapter)| chapter).collect())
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
    Selector::parse(css).map_err(|_error| SourceError::Other(format!("invalid selector {css}")))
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
        .map(|child| match child.value() {
            Node::Text(text) => text.text.to_string(),
            Node::Element(_) => " ".to_owned(),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => String::new(),
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    let raw = element.attr(attr).unwrap_or("").trim();
    if raw.is_empty() {
        return String::new();
    }
    base.join(raw)
        .map_or_else(|_| String::new(), |url| url.to_string())
}

fn without_domain(url: &str) -> String {
    url.strip_prefix(BASE_URL).unwrap_or(url).to_owned()
}

fn manga_url(manga: &SManga) -> String {
    if manga.url.starts_with("http") {
        manga.url.clone()
    } else {
        format!("{BASE_URL}{}", manga.url)
    }
}

fn parse_datetime(raw: Option<&str>) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    let Ok(datetime) = NaiveDateTime::parse_from_str(text.trim(), "%Y-%m-%d %H:%M:%S") else {
        return 0;
    };
    Local
        .from_local_datetime(&datetime)
        .earliest()
        .map_or(0, |value| value.timestamp_millis())
}

#[derive(serde::Deserialize)]
struct PayloadChaptersDto {
    data: Vec<ChapterDto>,
}

#[derive(serde::Deserialize)]
struct ChapterDto {
    id: i64,
    slug: String,
    #[serde(rename = "created_at", default)]
    created_at: Option<String>,
}

#[derive(serde::Deserialize)]
struct PageDto {
    #[serde(rename = "imgURL")]
    img_url: String,
}

fn filter_value(
    entries: &'static [(&'static str, &'static str)],
    state: i32,
) -> Option<&'static str> {
    entries
        .get(usize::try_from(state).unwrap_or(usize::MAX))
        .map(|(_, value)| *value)
        .filter(|value| !value.is_empty())
}

fn build_search_url(page: i32, query: &str, states: &[i32; 6]) -> Result<(Url, bool), SourceError> {
    let mut url = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    let mut segments: Vec<String> = Vec::new();
    let mut pairs: Vec<(&str, String)> = Vec::new();
    let mut searching = false;
    if query.trim().is_empty() {
        if let Some(value) = filter_value(GENRES, states[3]) {
            segments.push("genero".to_owned());
            segments.push(format!("{value}.html"));
        }
        if let Some(value) = filter_value(ALPHABET, states[4]) {
            segments.push("letra".to_owned());
            segments.push("manga.html".to_owned());
            pairs.push(("alpha", value.to_owned()));
        }
        if let Some(value) = filter_value(LISTS, states[5]) {
            segments.push(value.to_owned());
        }
    } else {
        if query.chars().count() < 3 {
            return Err(SourceError::Other(
                "La búsqueda debe tener al menos 3 caracteres".to_owned(),
            ));
        }
        searching = true;
        segments.push("buscar".to_owned());
        pairs.push(("query", query.to_owned()));
    }
    if page > 1 {
        pairs.push(("pages", page.to_string()));
    }
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base URL".to_owned()))?;
        for segment in &segments {
            path.push(segment);
        }
    }
    if !pairs.is_empty() {
        let mut serializer = url.query_pairs_mut();
        for (key, value) in pairs {
            serializer.append_pair(key, &value);
        }
    }
    Ok((url, searching))
}

fn parse_manga_grid(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let items = selector("div.page-item-detail")?;
    let names = selector("div.manga-name")?;
    let anchors = selector("a")?;
    let images = selector("img")?;
    let mangas = document
        .select(&items)
        .map(|element| {
            let title = element
                .select(&names)
                .next()
                .map_or_else(String::new, jsoup_text);
            let href = element
                .select(&anchors)
                .find_map(|anchor| anchor.attr("href"))
                .unwrap_or("");
            let thumbnail = element
                .select(&images)
                .find_map(|image| image.attr("src"))
                .map(|src| {
                    base.join(src)
                        .map_or_else(|_| String::new(), |url| url.to_string())
                });
            SManga {
                url: without_domain(
                    &base
                        .join(href)
                        .map_or_else(|_| String::new(), |url| url.to_string()),
                ),
                title: Some(title),
                thumbnail_url: thumbnail,
                ..SManga::default()
            }
        })
        .collect();
    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(document)?,
    })
}

fn has_next_page(document: &Html) -> Result<bool, SourceError> {
    let next = selector("ul.pagination a[rel=next]")?;
    Ok(document.select(&next).next().is_some())
}

fn contains_novela(element: ElementRef<'_>) -> bool {
    let Ok(divs) = selector("div") else {
        return false;
    };
    element
        .select(&divs)
        .any(|inner| own_text(inner).to_lowercase().contains("novela"))
}

fn parse_latest(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let container = selector("div.col-lg-8 > div#loop-content")?;
    let items = selector("div.list-group-item")?;
    let anchors = selector("a")?;
    let captitle = selector(".captitle")?;
    let mut mangas: Vec<SManga> = Vec::new();
    if let Some(list) = document.select(&container).next() {
        for element in list.select(&items) {
            if contains_novela(element) {
                continue;
            }
            let Some(anchor) = element.select(&anchors).next() else {
                return Err(SourceError::Other("missing manga link".to_owned()));
            };
            let href = abs_url(base, anchor, "href");
            let manga_url = href
                .rsplit_once('/')
                .map_or_else(|| href.clone(), |(head, _)| head.to_owned());
            let title = anchor
                .select(&captitle)
                .next()
                .map_or_else(|| jsoup_text(anchor), jsoup_text);
            let thumbnail = format!(
                "{}/cover/cover_250x350.jpg",
                manga_url.replace("/manga/", "/uploads/manga/")
            );
            let manga = SManga {
                url: without_domain(&manga_url),
                title: Some(title),
                thumbnail_url: Some(thumbnail),
                ..SManga::default()
            };
            if !mangas.iter().any(|existing| existing.url == manga.url) {
                mangas.push(manga);
            }
        }
    }
    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(document)?,
    })
}

fn parse_search(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let items = selector("div.c-tabs-item__content")?;
    let titles = selector("h4 a")?;
    let images = selector("img")?;
    let mangas = document
        .select(&items)
        .map(|element| {
            let texts: Vec<String> = element.select(&titles).map(jsoup_text).collect();
            let href = element
                .select(&titles)
                .find_map(|anchor| anchor.attr("href"))
                .unwrap_or("");
            let thumbnail = element
                .select(&images)
                .find_map(|image| image.attr("data-src"))
                .map(|src| {
                    base.join(src)
                        .map_or_else(|_| String::new(), |url| url.to_string())
                });
            SManga {
                url: without_domain(
                    &base
                        .join(href)
                        .map_or_else(|_| String::new(), |url| url.to_string()),
                ),
                title: Some(texts.join(" ")),
                thumbnail_url: thumbnail,
                ..SManga::default()
            }
        })
        .collect();
    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(document)?,
    })
}

#[async_trait]
impl Source for HeavenManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "NOTA: Los filtros se ignoran si se utiliza la búsqueda de texto.".to_owned(),
            },
            Filter::Header {
                name: "Sólo se puede utilizar un filtro a la vez.".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Géneros".to_owned(),
                values: GENRES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Alfabético".to_owned(),
                values: ALPHABET
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Lista Completa".to_owned(),
                values: LISTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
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
        let url = format!("{BASE_URL}/top?orderby=views&pages={page}");
        let (document, base) = self.get_doc(url).await?;
        parse_manga_grid(&document, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = if page == 1 {
            format!("{BASE_URL}/")
        } else {
            format!("{BASE_URL}/?pages={page}")
        };
        let (document, base) = self.get_doc(url).await?;
        parse_latest(&document, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut states = [0i32; 6];
        for change in filters {
            if let Some(state) = change.select_state
                && let Ok(position) = usize::try_from(change.position)
                && let Some(slot) = states.get_mut(position)
            {
                *slot = state;
            }
        }
        let (url, searching) = build_search_url(page, query, &states)?;
        let (document, base) = self.get_doc(url.to_string()).await?;
        if searching {
            parse_search(&document, &base)
        } else {
            parse_manga_grid(&document, &base)
        }
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        details: bool,
        chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated = if details {
            self.fetch_details(&manga).await?
        } else {
            manga.clone()
        };
        let list = if chapters_requested {
            self.fetch_chapters(&manga).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_id = chapter.url.rsplit_once('#').map_or("", |(_, id)| id).trim();
        if chapter_id.is_empty() {
            return Err(SourceError::Other(
                "Error al obtener el id del capítulo. Actualice la lista".to_owned(),
            ));
        }
        let (document, _) = self
            .get_doc(format!("{BASE_URL}/manga/ver/{chapter_id}"))
            .await?;
        let scripts = selector("script")?;
        let data = document
            .select(&scripts)
            .map(|script| script.text().collect::<String>())
            .find(|text| text.to_lowercase().contains("purl"))
            .ok_or_else(|| SourceError::Other("Script pages no encontrado".to_owned()))?;
        let json = PAGES_RE
            .as_ref()
            .and_then(|regex| regex.captures(&data))
            .and_then(|captures| captures.get(1))
            .map(|matched| matched.as_str())
            .ok_or_else(|| {
                SourceError::Other("No se pudo extraer el JSON de las páginas".to_owned())
            })?;
        let cleaned = TRAILING_COMMA_RE.as_ref().map_or_else(
            || json.to_owned(),
            |regex| regex.replace_all(json, "$1").into_owned(),
        );
        let pages: Vec<PageDto> = serde_json::from_str(&cleaned)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, dto)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(dto.img_url),
                music_key: None,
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
    fn builds_genre_url() {
        let (url, searching) = build_search_url(1, "", &[0, 0, 0, 1, 0, 0]).unwrap();
        assert!(!searching);
        assert_eq!(url.as_str(), "https://heavenmanga.com/genero/accion.html");
    }

    #[test]
    fn builds_search_url_with_page() {
        let (url, searching) = build_search_url(2, "love", &[0; 6]).unwrap();
        assert!(searching);
        assert_eq!(
            url.as_str(),
            "https://heavenmanga.com/buscar?query=love&pages=2"
        );
    }

    #[test]
    fn rejects_short_queries() {
        assert!(build_search_url(1, "ab", &[0; 6]).is_err());
    }

    #[test]
    fn parses_local_datetime() {
        let parsed = parse_datetime(Some("2026-11-29 06:47:12"));
        let expected = Local
            .with_ymd_and_hms(2026, 11, 29, 6, 47, 12)
            .single()
            .map_or(0, |value| value.timestamp_millis());
        assert_eq!(parsed, expected);
        assert_eq!(parse_datetime(None), 0);
        assert_eq!(parse_datetime(Some("nope")), 0);
    }
}
