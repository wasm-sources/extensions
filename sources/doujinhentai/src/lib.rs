#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod html;
mod parse;
mod query;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::absolute;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://doujinhentai.net";
const SOURCE_ID: i64 = 3_895_171_315_878_328_595;

const GENRES: &[(&str, &str)] = &[
    ("<todos>", ""),
    ("Ahegao", "ahegao"),
    ("Anal", "anal"),
    ("Bikini", "bikini"),
    ("Casadas", "casadas"),
    ("Chica Con Pene", "chica-con-pene"),
    ("Cosplay", "cosplay"),
    ("Doble Penetracion", "doble-penetracion"),
    ("Ecchi", "ecchi"),
    ("Embarazada", "embarazada"),
    ("Enfermera", "enfermera"),
    ("Escolares", "escolares"),
    ("Full Color", "full-colo"),
    ("Futanari", "futanari"),
    ("Grandes Pechos", "grandes-pechos"),
    ("Harem", "harem"),
    ("Incesto", "incesto"),
    ("Interracial", "interracial"),
    ("Juguetes Sexuales", "juguetes-sexuales"),
    ("Lolicon", "lolicon"),
    ("Maduras", "maduras"),
    ("Mamadas", "mamadas"),
    ("Masturbacion", "masturbacion"),
    ("MILF", "milf"),
    ("Orgias", "orgias"),
    ("Profesores", "profesores"),
    ("Romance", "romance"),
    ("Shota", "shota"),
    ("Sin Censura", "sin-censura"),
    ("Sirvientas", "sirvientas"),
    ("Tentaculos", "tentaculos"),
    ("Tetonas", "tetonas"),
    ("Virgenes", "virgenes"),
    ("Yaoi", "yaoi"),
    ("Yuri", "yuri"),
];

const WORK_TYPES: &[(&str, &str)] = &[
    ("<todos>", ""),
    ("Doujin", "doujin"),
    ("Manga", "manga"),
    ("Comic", "comic"),
];

const SORTS: &[(&str, &str)] = &[
    ("Alfabético", "alphabet"),
    ("Más vistos", "views"),
    ("Más recientes", "last"),
];

const LETTERS: &[(&str, &str)] = &[
    ("<todas>", ""),
    ("#  (0-9)", "0"),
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
    ("Ñ", "ñ"),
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
];

const ARTIST_POSITION: i32 = 10;
const AUTHOR_POSITION: i32 = 11;
const SCANLATOR_POSITION: i32 = 14;

pub struct DoujinHentai {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl DoujinHentai {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "DoujinHentai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("DoujinHentai ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url, Response), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base, response))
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

fn absolute_url(raw_url: &str) -> String {
    absolute(BASE_URL, raw_url)
}

fn list_url(orderby: &str, page: i32) -> String {
    format!("{BASE_URL}/lista-manga-hentai?orderby={orderby}&page={page}")
}

fn search_url(page: i32, query: &str, filters: &[FilterChange]) -> String {
    if !query.trim().is_empty() {
        return format!(
            "{BASE_URL}/lista-manga-hentai?search={}&page={page}",
            query::query_value(query)
        );
    }

    let genre = query::index_or(
        GENRES,
        query::selected(filters, query::FilterKind::Genre, GENRES.len()),
    );
    let artist = query::entered(filters, ARTIST_POSITION);
    let author = query::entered(filters, AUTHOR_POSITION);
    let scanlator = query::entered(filters, SCANLATOR_POSITION);
    let letter = query::index_or(
        LETTERS,
        query::selected(filters, query::FilterKind::Letter, LETTERS.len()),
    );
    let work_type = query::index_or(
        WORK_TYPES,
        query::selected(filters, query::FilterKind::WorkType, WORK_TYPES.len()),
    );
    let order_by = query::index_or(
        SORTS,
        Some(query::selected(filters, query::FilterKind::Sort, SORTS.len()).unwrap_or_default()),
    );

    let mut path = "/lista-manga-hentai".to_owned();
    let mut query_order = None;
    if !genre.is_empty() {
        path = format!(
            "/lista-manga-hentai/category/{}",
            query::path_segment(genre)
        );
    } else if !artist.is_empty() {
        path = format!(
            "/lista-manga-hentai/artist/{}",
            query::path_segment(&artist)
        );
    } else if !author.is_empty() {
        path = format!(
            "/lista-manga-hentai/author/{}",
            query::path_segment(&author)
        );
    } else if !scanlator.is_empty() {
        path = format!("/user/{}", query::path_segment(&scanlator));
    } else if !letter.is_empty() {
        path = format!("/lista-manga-hentai/letra/{}", query::path_segment(letter));
    } else if !work_type.is_empty() {
        path = format!("/lista-de-{}", query::path_segment(work_type));
    } else if !order_by.is_empty() {
        query_order = Some(order_by);
    }

    match query_order {
        Some(order) => format!("{BASE_URL}{path}?orderby={order}&page={page}"),
        None => format!("{BASE_URL}{path}?page={page}"),
    }
}

fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "La búsqueda por texto ignora los filtros".to_owned(),
        },
        Filter::Header {
            name: "Los filtros de ruta son mutuamente excluyentes".to_owned(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Select {
            name: "Género".to_owned(),
            values: GENRES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Select {
            name: "Tipo de obra".to_owned(),
            values: WORK_TYPES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Select {
            name: "Ordenar por (sin otros filtros)".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Buscar por artista o autor exacto (ej: saigado, milftoon)".to_owned(),
        },
        Filter::Text {
            name: "Artista (ej: saigado, milftoon)".to_owned(),
            default: String::new(),
        },
        Filter::Text {
            name: "Autor (ej: horori, milftoon)".to_owned(),
            default: String::new(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Buscar por scanlator/usuario exacto (ej: NekoCreme, Fritz Translations)"
                .to_owned(),
        },
        Filter::Text {
            name: "Scanlator/usuario (ej: NekoCreme, Fritz Translations)".to_owned(),
            default: String::new(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Filtrar por primera letra del título".to_owned(),
        },
        Filter::Select {
            name: "Primera letra".to_owned(),
            values: LETTERS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
    ]
}

#[async_trait]
impl Source for DoujinHentai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base, _) = self.get_doc(list_url("views", page)).await?;
        parse::mangas_page(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base, _) = self.get_doc(list_url("last", page)).await?;
        parse::mangas_page(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (doc, base, _) = self.get_doc(search_url(page, query, filters)).await?;
        parse::mangas_page(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, _) = self.get_doc(absolute_url(&manga.url)).await?;
        let details = parse::manga_details(&doc, &base)?;
        let chapters = parse::chapters(&doc, &base)?;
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
        let manga_url = manga.map(|manga| absolute_url(&manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(absolute_url(&chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base, _) = self.get_doc(absolute_url(&chapter.url)).await?;
        parse::page_list(&doc, &base)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn change(position: i32, select_state: Option<i32>, text: Option<&str>) -> FilterChange {
        FilterChange {
            position,
            select_state,
            text_state: text.map(str::to_owned),
            ..FilterChange::default()
        }
    }

    #[test]
    fn search_url_uses_the_query_when_present() {
        assert_eq!(
            search_url(2, "love", &[]),
            "https://doujinhentai.net/lista-manga-hentai?search=love&page=2"
        );
    }

    #[test]
    fn search_url_puts_the_genre_in_the_path_and_skips_the_order() {
        assert_eq!(
            search_url(1, "", &[change(3, Some(1), None)]),
            "https://doujinhentai.net/lista-manga-hentai/category/ahegao?page=1"
        );
    }

    #[test]
    fn search_url_falls_back_to_the_default_order() {
        assert_eq!(
            search_url(1, "", &[]),
            "https://doujinhentai.net/lista-manga-hentai?orderby=alphabet&page=1"
        );
    }

    #[test]
    fn search_url_orders_the_route_filters() {
        let changes = [
            change(3, Some(2), None),
            change(10, None, Some("saigado")),
            change(17, Some(2), None),
        ];
        assert_eq!(
            search_url(1, "", &changes),
            "https://doujinhentai.net/lista-manga-hentai/category/anal?page=1"
        );
        assert_eq!(
            search_url(1, "", &changes[1..]),
            "https://doujinhentai.net/lista-manga-hentai/artist/saigado?page=1"
        );
    }

    #[test]
    fn search_url_builds_the_work_type_and_letter_routes() {
        assert_eq!(
            search_url(3, "", &[change(5, Some(2), None)]),
            "https://doujinhentai.net/lista-de-manga?page=3"
        );
        assert_eq!(
            search_url(1, "", &[change(17, Some(2), None)]),
            "https://doujinhentai.net/lista-manga-hentai/letra/a?page=1"
        );
    }
}
