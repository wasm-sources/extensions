#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manhwaweb.com";
const API_URL: &str = "https://api.manhwaweb.com";
const SOURCE_ID: i64 = 5_943_212_552_955_476_721;

const TYPES: &[(&str, &str)] = &[
    ("Ver todo", ""),
    ("Manhwa", "manhwa"),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
];

const DEMOGRAPHICS: &[(&str, &str)] = &[
    ("Ver todo", ""),
    ("Seinen", "seinen"),
    ("Shonen", "shonen"),
    ("Josei", "josei"),
    ("Shojo", "shojo"),
];

const STATUSES: &[(&str, &str)] = &[
    ("Ver todo", ""),
    ("Publicándose", "publicandose"),
    ("Finalizado", "finalizado"),
];

const EROTIC: &[(&str, &str)] = &[("Ver todo", ""), ("Sí", "si"), ("No", "no")];

const GENRES: &[(&str, i32)] = &[
    ("Acción", 3),
    ("Aventura", 29),
    ("Comedia", 18),
    ("Drama", 1),
    ("Recuentos de la vida", 42),
    ("Romance", 2),
    ("Venganza", 5),
    ("Harem", 6),
    ("Fantasia", 23),
    ("Sobrenatural", 31),
    ("Tragedia", 25),
    ("Psicológico", 43),
    ("Horror", 32),
    ("Thriller", 44),
    ("Historias cortas", 28),
    ("Ecchi", 30),
    ("Gore", 34),
    ("Girls love", 27),
    ("Boys love", 45),
    ("Reencarnación", 41),
    ("Sistema de niveles", 37),
    ("Ciencia ficción", 33),
    ("Apocalíptico", 38),
    ("Artes Marciales", 39),
    ("Superpoderes", 40),
    ("Cultivación (cultivo)", 35),
    ("Milf", 8),
];

const SORTS: &[(&str, &str)] = &[
    ("Alfabético", "alfabetico"),
    ("Creación", "creacion"),
    ("Num. Capítulos", "num_chapter"),
];

pub struct ManhwaWeb {
    info: SourceInfo,
    net: Net,
}

impl ManhwaWeb {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ManhwaWeb".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("ManhwaWeb ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_details(&self, slug: &str) -> Result<ComicDetailsDto, SourceError> {
        self.get_json(format!("{API_URL}/manhwa/see/{slug}")).await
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

fn filter_value(entries: &'static [(&'static str, &'static str)], state: i32) -> &'static str {
    entries
        .get(usize::try_from(state).unwrap_or(usize::MAX))
        .map_or("", |(_, value)| *value)
}

#[derive(Deserialize)]
struct PayloadPopularDto {
    top: PopularDto,
}

#[derive(Deserialize)]
struct PopularDto {
    manhwas_esp: Vec<PopularComicDto>,
    manhwas_raw: Vec<PopularComicDto>,
}

#[derive(Deserialize)]
struct PopularComicDto {
    link: String,
    numero: i64,
    name: String,
    imagen: String,
}

impl PopularComicDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            title: Some(self.name.clone()),
            thumbnail_url: Some(self.imagen.clone()),
            url: self
                .link
                .strip_prefix('/')
                .unwrap_or(&self.link)
                .replace("manga/", "manhwa/"),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct PayloadLatestDto {
    manhwas: LatestDto,
}

#[derive(Deserialize)]
struct LatestDto {
    #[serde(rename = "manhwas_esp")]
    esp: Vec<LatestComicDto>,
    #[serde(rename = "manhwas_raw")]
    raw: Vec<LatestComicDto>,
    #[serde(rename = "_manhwas")]
    raw18: Vec<LatestComicDto>,
}

#[derive(Deserialize)]
struct LatestComicDto {
    create: i64,
    id_rel: String,
    name_manhwa: String,
    img: String,
}

impl LatestComicDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            title: Some(self.name_manhwa.clone()),
            thumbnail_url: Some(self.img.clone()),
            url: format!("manhwa/{}", self.id_rel),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct PayloadSearchDto {
    data: Vec<SearchComicDto>,
    next: bool,
}

#[derive(Deserialize)]
struct SearchComicDto {
    real_id: String,
    the_real_name: String,
    #[serde(rename = "_imagen")]
    imagen: String,
}

impl SearchComicDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            title: Some(self.the_real_name.clone()),
            thumbnail_url: Some(self.imagen.clone()),
            url: format!("manhwa/{}", self.real_id),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct ComicDetailsDto {
    #[serde(rename = "_id")]
    id: String,
    real_id: String,
    name_esp: String,
    #[serde(rename = "_sinopsis")]
    description: Option<String>,
    #[serde(rename = "_status")]
    status: String,
    #[serde(rename = "_name")]
    alternative_name: Option<String>,
    #[serde(rename = "_imagen")]
    thumbnail: String,
    #[serde(rename = "_categoris")]
    genres: Vec<Map<String, serde_json::Value>>,
    autor: Vec<CreatorDto>,
    artista: Vec<CreatorDto>,
    chapters: Vec<ChapterDto>,
}

impl ComicDetailsDto {
    fn to_smanga(&self) -> SManga {
        let mut description = self.description.clone();
        if let Some(alternative) = self
            .alternative_name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
        {
            let mut text = description.unwrap_or_else(|| "null".to_owned());
            if !text.trim().is_empty() {
                text.push_str("\n\n");
            }
            text.push_str("Nombres alternativos: ");
            text.push_str(alternative);
            description = Some(text);
        }
        let genre: Vec<String> = self
            .genres
            .iter()
            .filter_map(|genre| genre.values().next().and_then(|value| value.as_str()))
            .map(str::to_owned)
            .collect();
        let authors = self
            .autor
            .iter()
            .map(|creator| creator.name.clone())
            .collect::<Vec<_>>()
            .join(", ");
        let artists = self
            .artista
            .iter()
            .map(|creator| creator.name.clone())
            .collect::<Vec<_>>()
            .join(", ");
        SManga {
            url: format!("manhwa/{}", self.real_id),
            title: Some(self.name_esp.clone()),
            thumbnail_url: Some(self.thumbnail.clone()),
            description,
            status: match self.status.as_str() {
                "publicandose" => 1,
                "finalizado" => 2,
                _ => 0,
            },
            genres: genre.clone(),
            alt_titles: self.alternative_name.iter().cloned().collect(),
            genre: Some(genre.join(", ")),
            author: (!authors.is_empty()).then_some(authors),
            artist: (!artists.is_empty()).then_some(artists),
            initialized: true,
            ..SManga::default()
        }
    }

    fn chapters(&self) -> Vec<SChapter> {
        let mut chapters: Vec<_> = self.chapters.iter().collect();
        chapters.sort_by(|a, b| b.chapter.total_cmp(&a.chapter));
        chapters
            .into_iter()
            .flat_map(|chapter| {
                chapter.versions.iter().filter_map(|version| {
                    version.to_schapter(chapter.chapter, &self.id, &self.real_id)
                })
            })
            .collect()
    }
}

#[derive(Deserialize)]
struct CreatorDto {
    name: String,
}

#[derive(Deserialize)]
struct ChapterDto {
    chapter: f64,
    versions: Vec<ChapterVersionDto>,
}

#[derive(Deserialize)]
struct ChapterVersionDto {
    link: String,
    #[serde(default)]
    joint: Vec<CreatorDto>,
    #[serde(default)]
    create: Option<i64>,
}

impl ChapterVersionDto {
    fn to_schapter(&self, number: f64, id: &str, real_id: &str) -> Option<SChapter> {
        let date_upload = self.create?;
        let names: Vec<String> = self
            .joint
            .iter()
            .map(|creator| creator.name.trim().to_owned())
            .filter(|name| !name.is_empty())
            .collect();
        let scanlator = if names.is_empty() {
            "ManhwaWeb Bot".to_owned()
        } else {
            names.join(", ")
        };
        let absolute = self.link.replace(id, real_id);
        let url = absolute
            .strip_prefix(BASE_URL)
            .unwrap_or(&absolute)
            .to_owned();
        Some(SChapter {
            name: format!("Capítulo {number}"),
            number: Some(number.to_string()),
            scanlators: if names.is_empty() {
                vec![scanlator.clone()]
            } else {
                names
            },
            chapter_number: number.to_string().parse().unwrap_or(-1.0),
            date_upload,
            url,
            scanlator: Some(scanlator),
            ..SChapter::default()
        })
    }
}

#[derive(Deserialize)]
struct PageDto {
    img: Vec<String>,
}

fn build_search_url(page: i32, query: &str, states: &SearchStates) -> Result<Url, SourceError> {
    let mut url = Url::parse(&format!("{API_URL}/manhwa/library"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let genre_ids = states
        .genres
        .iter()
        .enumerate()
        .filter(|(_, selected)| **selected)
        .filter_map(|(index, _)| GENRES.get(index).map(|(_, id)| id.to_string()))
        .collect::<Vec<_>>()
        .join("a");
    let sort = SORTS
        .get(usize::try_from(states.sort.index).unwrap_or(usize::MAX))
        .map_or("alfabetico", |(_, value)| *value);
    let direction = if states.sort.ascending { "asc" } else { "desc" };
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("buscar", query);
        pairs.append_pair("tipo", filter_value(TYPES, states.kind));
        pairs.append_pair("demografia", filter_value(DEMOGRAPHICS, states.demography));
        pairs.append_pair("estado", filter_value(STATUSES, states.status));
        pairs.append_pair("erotico", filter_value(EROTIC, states.erotic));
        pairs.append_pair("generes", &genre_ids);
        pairs.append_pair("order_dir", direction);
        pairs.append_pair("order_item", sort);
        pairs.append_pair("page", &(page - 1).to_string());
    }
    Ok(url)
}

struct SearchStates {
    kind: i32,
    demography: i32,
    status: i32,
    erotic: i32,
    genres: Vec<bool>,
    sort: SortSelection,
}

impl Default for SearchStates {
    fn default() -> Self {
        Self {
            kind: 0,
            demography: 0,
            status: 0,
            erotic: 0,
            genres: vec![false; GENRES.len()],
            sort: SortSelection {
                index: 0,
                ascending: false,
            },
        }
    }
}

fn apply_changes(states: &mut SearchStates, filters: &[FilterChange]) {
    for change in filters {
        let Ok(position) = usize::try_from(change.position) else {
            continue;
        };
        match position {
            0 => {
                if let Some(state) = change.select_state {
                    states.kind = state;
                }
            }
            1 => {
                if let Some(state) = change.select_state {
                    states.demography = state;
                }
            }
            2 => {
                if let Some(state) = change.select_state {
                    states.status = state;
                }
            }
            3 => {
                if let Some(state) = change.select_state {
                    states.erotic = state;
                }
            }
            5 => {
                if let Some(group) = change.group_change.as_deref()
                    && let Ok(genre) = usize::try_from(group.position)
                    && let Some(slot) = states.genres.get_mut(genre)
                    && let Some(selected) = group.check_box_state
                {
                    *slot = selected;
                }
            }
            7 => {
                if let Some(sort) = change.sort_state {
                    states.sort = sort;
                }
            }
            _ => {}
        }
    }
}

#[async_trait]
impl Source for ManhwaWeb {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let select = |name: &str, entries: &[(&str, &str)]| Filter::Select {
            name: name.to_owned(),
            values: entries
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        };
        Ok(vec![
            select("Tipo", TYPES),
            select("Demografía", DEMOGRAPHICS),
            select("Estado", STATUSES),
            select("Erótico", EROTIC),
            Filter::Separator {
                name: String::new(),
            },
            Filter::Group {
                name: "Géneros".to_owned(),
                filters: GENRES
                    .iter()
                    .map(|(name, _)| Filter::CheckBox {
                        name: (*name).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Sort {
                name: "Ordenar por".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: Some(SortSelection {
                    index: 0,
                    ascending: false,
                }),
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let payload: PayloadPopularDto = self.get_json(format!("{API_URL}/manhwa/nuevos")).await?;
        let mut seen: Vec<String> = Vec::new();
        let mut comics: Vec<&PopularComicDto> = Vec::new();
        for comic in payload
            .top
            .manhwas_esp
            .iter()
            .chain(payload.top.manhwas_raw.iter())
        {
            if seen.contains(&comic.link) {
                continue;
            }
            seen.push(comic.link.clone());
            comics.push(comic);
        }
        comics.sort_by_key(|comic| std::cmp::Reverse(comic.numero));
        Ok(MangasPage {
            mangas: comics.into_iter().map(PopularComicDto::to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let payload: PayloadLatestDto = self
            .get_json(format!("{API_URL}/latest/new-manhwa"))
            .await?;
        let mut seen: Vec<String> = Vec::new();
        let mut comics: Vec<&LatestComicDto> = Vec::new();
        for comic in payload
            .manhwas
            .esp
            .iter()
            .chain(payload.manhwas.raw.iter())
            .chain(payload.manhwas.raw18.iter())
        {
            if seen.contains(&comic.id_rel) {
                continue;
            }
            seen.push(comic.id_rel.clone());
            comics.push(comic);
        }
        comics.sort_by_key(|comic| std::cmp::Reverse(comic.create));
        Ok(MangasPage {
            mangas: comics.into_iter().map(LatestComicDto::to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut states = SearchStates::default();
        apply_changes(&mut states, filters);
        let url = build_search_url(page, query, &states)?;
        let payload: PayloadSearchDto = self.get_json(url.to_string()).await?;
        Ok(MangasPage {
            mangas: payload.data.iter().map(SearchComicDto::to_smanga).collect(),
            has_next_page: payload.next,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga
            .url
            .strip_suffix('/')
            .unwrap_or(&manga.url)
            .rsplit('/')
            .next()
            .unwrap_or("");
        let dto = self.get_details(slug).await?;
        Ok(MangaUpdate {
            manga: dto.to_smanga(),
            chapters: dto.chapters(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let slug = chapter
            .url
            .strip_suffix('/')
            .unwrap_or(&chapter.url)
            .rsplit('/')
            .next()
            .unwrap_or("");
        let payload: PageDto = self
            .get_json(format!("{API_URL}/chapters/see_new/{slug}"))
            .await?;
        Ok(payload
            .img
            .into_iter()
            .filter(|image| image.starts_with("http"))
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image),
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
    fn builds_default_search_url() {
        let url = build_search_url(1, "", &SearchStates::default()).unwrap();
        assert_eq!(
            url.as_str(),
            "https://api.manhwaweb.com/manhwa/library?buscar=&tipo=&demografia=&estado=&erotico=&generes=&order_dir=desc&order_item=alfabetico&page=0"
        );
    }

    #[test]
    fn builds_search_url_with_genres_and_sort() {
        let mut states = SearchStates {
            kind: 1,
            sort: SortSelection {
                index: 2,
                ascending: true,
            },
            ..SearchStates::default()
        };
        *states.genres.first_mut().unwrap() = true;
        *states.genres.get_mut(2).unwrap() = true;
        let url = build_search_url(2, "love", &states).unwrap();
        assert_eq!(
            url.as_str(),
            "https://api.manhwaweb.com/manhwa/library?buscar=love&tipo=manhwa&demografia=&estado=&erotico=&generes=3a18&order_dir=asc&order_item=num_chapter&page=1"
        );
    }

    #[test]
    fn normalizes_popular_links() {
        let comic = PopularComicDto {
            link: "/manga/abc_1".to_owned(),
            numero: 5,
            name: "name".to_owned(),
            imagen: "image".to_owned(),
        };
        assert_eq!(comic.to_smanga().url, "manhwa/abc_1");
    }
}
