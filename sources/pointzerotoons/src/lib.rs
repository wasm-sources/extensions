#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{
    abs_url, jsoup_text, parse_selector, select_first, select_first_in, text_or_null,
    without_domain,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://kitsuneyako.com";
const SOURCE_ID: i64 = 2_210_021_497_257_492_329;
const NOVEL_MARKER: &str = "(NOVEL)";

const SORT_VALUES: &[(&str, &str)] = &[
    ("popular", "Popular"),
    ("updated", "Atualizados"),
    ("title", "Título (A-Z)"),
];

const STATUS_VALUES: &[(&str, &str)] = &[
    ("", "Todos"),
    ("Ongoing", "Ongoing"),
    ("Completed", "Completed"),
    ("Hiatus", "Hiatus"),
    ("Dropped", "Dropped"),
    ("on-going", "on-going"),
    ("Canceled", "Canceled"),
];

const TYPE_VALUES: &[(&str, &str)] = &[
    ("", "Todos"),
    ("Manga", "Manga"),
    ("Manhwa", "Manhwa"),
    ("Manhua", "Manhua"),
    ("One Shot", "One Shot"),
    ("Comic", "Comic"),
];

const GENRE_VALUES: &[(&str, &str)] = &[
    ("", "Todos"),
    ("4-koma", "4-koma"),
    ("acao", "Ação"),
    ("acao-social", "Ação Social"),
    ("action", "Action"),
    ("adaptacao", "Adaptação"),
    ("adulto", "Adulto"),
    ("adventure", "Adventure"),
    ("alienigenas", "Alienígenas"),
    ("aliens", "Aliens"),
    ("amnesia", "Amnésia"),
    ("amor-entre-garotas", "Amor Entre Garotas"),
    ("animais", "Animais"),
    ("animal", "Animal"),
    ("anti-heroi", "Antí-Herói"),
    ("antologia", "Antologia"),
    ("apocalipse", "Apocalipse"),
    ("apocaliptico", "Apocalíptico"),
    ("argos", "Argos"),
    ("armas", "Armas"),
    ("artes-marciais", "Artes Marciais"),
    ("aventura", "Aventura"),
    ("basquete", "Basquete"),
    ("carros", "Carros"),
    ("casamento", "casamento"),
    ("colegial", "colegial"),
    ("colorido", "colorido"),
    ("comedia", "Comédia"),
    ("comedy", "Comedy"),
    ("conspiracao", "Conspiração"),
    ("cooking", "Cooking"),
    ("corrida", "corrida"),
    ("cotidiano", "Cotidiano"),
    ("cowboys", "Cowboys"),
    ("cozinha", "Cozinha"),
    ("crime", "Crime"),
    ("culinaria", "Culinária"),
    ("cultivo", "Cultivo"),
    ("danca", "Dança"),
    ("delinquentes", "Delinquentes"),
    ("delinquents", "Delinquents"),
    ("deliquentes", "Deliquentes"),
    ("demonio", "Demônio"),
    ("demonios", "Demônios"),
    ("doujinshi", "Doujinshi"),
    ("dragoes", "Dragões"),
    ("drama", "Drama"),
    ("dungeon", "Dungeon"),
    ("ecchi", "Ecchi"),
    ("erotico", "erotico"),
    ("escolar", "Escolar"),
    ("escritorio", "Escritório"),
    ("esporte", "Esporte"),
    ("esportes", "Esportes"),
    ("exploracao", "Exploração"),
    ("familia", "Família"),
    ("fantasia", "Fantasia"),
    ("fantasia-sombria", "Fantasia Sombria"),
    ("fantasma", "Fantasma"),
    ("fantasy", "Fantasy"),
    ("ficcao", "Ficção"),
    ("ficcao-cientifica", "Ficção Científica"),
    ("filme-de-acao", "Filme de ação"),
    ("filosofico", "Filosófico"),
    ("full-color", "Full color"),
    ("gamelit", "GameLit"),
    ("games-tradicionais", "Games tradicionais"),
    ("gangues", "Gangues"),
    ("garotas-magicas", "Garotas Mágicas"),
    ("garotas-monstro", "Garotas Monstro"),
    ("gender-bender", "Gender Bender"),
    ("girlslove", "Girls'Love"),
    ("gore", "Gore"),
    ("gyaru", "Gyaru"),
    ("habilidades", "Habilidades"),
    ("harem", "Harém"),
    ("harem-reverso", "Harém Reverso"),
    ("historica", "Histórica"),
    ("historico", "Histórico"),
    ("horro", "horro"),
    ("horror", "Horror"),
    ("isek", "isek"),
    ("isekai", "Isekai"),
    ("jogo", "Jogo"),
    ("jogos", "Jogos"),
    ("jogos-de-video", "Jogos de vídeo"),
    ("josei", "Josei"),
    ("loli", "Loli"),
    ("long-strip", "Long Strip"),
    ("luta", "Luta"),
    ("maduro", "Maduro"),
    ("mafia", "Máfia"),
    ("magia", "Magia"),
    ("manhua", "Manhua"),
    ("manhwa", "Manhwa"),
    ("martial-arts", "Martial Arts"),
    ("mecha", "Mecha"),
    ("medicina", "Medicina"),
    ("medico", "Médico"),
    ("medieval", "Medieval"),
    ("militar", "Militar"),
    ("misterio", "Mistério"),
    ("mitologia", "Mitologia"),
    ("monstros", "Monstros"),
    ("mundo-virtual", "Mundo Virtual"),
    ("murim", "Murim"),
    ("musica", "Música"),
    ("mystery", "Mystery"),
    ("necromancia", "Necromancia"),
    ("ninja", "Ninja"),
    ("office-workers", "Office Workers"),
    ("one", "One"),
    ("oneshot", "Oneshot"),
    ("pets", "Pets"),
    ("policial", "Policial"),
    ("pos-apocaliptico", "Pós-Apocalíptico"),
    ("premiado", "Premiado"),
    ("protagonista-feminina", "protagonista Feminina"),
    ("protagonista-genio", "Protagonista gênio"),
    ("protagonista-masculino", "Protagonista Masculino"),
    ("psicologico", "Psicológico"),
    ("psychological", "Psychological"),
    ("rakugo", "Rakugo"),
    ("realidade-virtual", "Realidade Virtual"),
    ("reencarnacao", "Reencarnação"),
    ("regressao", "Regressão"),
    (
        "regressao-deslizamento-temporal",
        "Regressão/Deslizamento Temporal",
    ),
    ("reincarnation", "Reincarnation"),
    ("retorno", "Retorno"),
    ("romance", "Romance"),
    ("samurai", "Samurai"),
    ("sangue", "Sangue"),
    ("sci-fi", "SCI-FI"),
    ("seinen", "Seinen"),
    ("shonen", "shonen"),
    ("shota", "Shota"),
    ("shoujo", "Shoujo"),
    ("shounen", "Shounen"),
    ("shounen-tipo", "Shounen Tipo"),
    ("sistema", "Sistema"),
    ("sistema-de-jogo", "Sistema de Jogo"),
    ("slice-of-life", "Slice of Life"),
    ("smut", "Smut"),
    ("sobrenatural", "Sobrenatural"),
    ("sobrevivencia", "Sobrevivência"),
    ("steampunk", "Steampunk"),
    ("sugestivo", "Sugestivo"),
    ("super-poderes", "Super Poderes"),
    ("super-heroi", "Super-Herói"),
    ("supernatural", "Supernatural"),
    ("survival", "Survival"),
    ("suspense", "Suspense"),
    ("terror", "Terror"),
    ("thriller", "Thriller"),
    ("tira-longa", "Tira Longa"),
    ("tiro", "Tiro"),
    ("trabalhadores-de-escritorio", "Trabalhadores de Escritório"),
    ("tragedia", "Tragédia"),
    ("tragedias", "Tragédias"),
    ("transmigracao", "Transmigração"),
    ("tregedia", "Tregédia"),
    ("triangulo-amoroso", "Triângulo Amoroso"),
    ("troca-de-genero", "Troca de Gênero"),
    ("um-recorte-da-vida", "Um recorte da vida"),
    ("vampiros", "Vampiros"),
    ("viagem-dimensional", "Viagem Dimensional"),
    ("viagem-no-tempo", "Viagem no Tempo"),
    ("vida", "Vida"),
    ("vida-escolar", "Vida Escolar"),
    ("video-games", "Video Games"),
    ("viking", "Viking"),
    ("vila", "Vilã"),
    ("vinganca", "Vingança"),
    ("violencia", "violencia"),
    ("web-comic", "Web Comic"),
    ("webcomic", "Webcomic"),
    ("webtoon", "Webtoon"),
    ("wuxia", "Wuxia"),
    ("xianxia", "Xianxia"),
    ("xuanhuan", "Xuanhuan"),
    ("yaoi", "Yaoi"),
    ("yuri", "Yuri"),
    ("zombie", "Zombie"),
    ("zumbi", "Zumbi"),
];

pub struct PointZeroToons {
    info: SourceInfo,
    net: Net,
}

impl PointZeroToons {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Point Zero Toons".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Point Zero Toons ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(scraper::Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((scraper::Html::parse_document(&response.text()), base))
    }

    async fn search_page(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let order = select_value(filters, 0, SORT_VALUES);
        let status = select_value(filters, 2, STATUS_VALUES);
        let manga_type = select_value(filters, 4, TYPE_VALUES);
        let genre = select_value(filters, 6, GENRE_VALUES);
        let url = manga_list_url(page, &order, query, &status, &manga_type, &genre);
        let (doc, base) = self.get_doc(url).await?;
        parse_manga_list(&doc, &base)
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

fn select_value(changes: &[FilterChange], position: i32, values: &[(&str, &str)]) -> String {
    let state = changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    values
        .get(state)
        .map_or_else(String::new, |(value, _)| (*value).to_owned())
}

fn labels(values: &[(&str, &str)]) -> Vec<String> {
    values
        .iter()
        .map(|(_, label)| (*label).to_owned())
        .collect()
}

fn manga_list_url(
    page: i32,
    order: &str,
    query: &str,
    status: &str,
    manga_type: &str,
    genre: &str,
) -> String {
    let path = if page > 1 {
        format!("{BASE_URL}/manga/page/{page}/")
    } else {
        format!("{BASE_URL}/manga/")
    };
    let mut url = format!("{path}?order={}", query_component(order));
    if !query.is_empty() {
        url.push_str("&s=");
        url.push_str(&query_component(query));
    }
    if !status.is_empty() {
        url.push_str("&status=");
        url.push_str(&query_component(status));
    }
    if !manga_type.is_empty() {
        url.push_str("&type=");
        url.push_str(&query_component(manga_type));
    }
    if !genre.is_empty() {
        url.push_str("&genre=");
        url.push_str(&query_component(genre));
    }
    url
}

fn parse_manga_list(doc: &scraper::Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_sel = parse_selector("article.inkra-catalog-card")?;
    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        let media = select_first_in(card, "a.inkra-catalog-card__media")?
            .ok_or_else(|| SourceError::Other("missing catalog card link".to_owned()))?;
        let title_element = select_first_in(card, "h3 a")?
            .ok_or_else(|| SourceError::Other("missing catalog card title".to_owned()))?;
        let title = jsoup_text(title_element);
        if title.to_lowercase().contains(&NOVEL_MARKER.to_lowercase()) {
            continue;
        }
        let thumbnail_url = select_first_in(card, "img")?.map(|img| abs_url(base, img, "src"));
        mangas.push(SManga {
            url: without_domain(&abs_url(base, media, "href")),
            title: Some(title),
            thumbnail_url,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..SManga::default()
        });
    }
    let has_next_page = select_first(doc, "a.next.page-numbers")?.is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_manga_details(
    doc: &scraper::Html,
    base: &Url,
    manga: SManga,
) -> Result<SManga, SourceError> {
    let title_element = select_first(doc, "h1.inkra-page-title")?
        .ok_or_else(|| SourceError::Other("missing page title".to_owned()))?;
    let thumbnail_url =
        select_first(doc, ".inkra-series-cover img")?.map(|img| abs_url(base, img, "src"));
    let description = select_first(doc, ".inkra-series-synopsis")?.and_then(text_or_null);
    let author = detail(doc, "Autor")?;
    let genre = detail(doc, "Tipo")?.map(|value| uppercase_first(&value));
    let status = match detail(doc, "Status")?
        .map(|value| value.to_lowercase())
        .as_deref()
    {
        Some("ongoing" | "on-going") => 1,
        Some("completed") => 2,
        Some("hiatus") => 6,
        Some("dropped") => 7,
        Some("canceled") => 5,
        _ => 0,
    };
    Ok(SManga {
        title: Some(jsoup_text(title_element)),
        thumbnail_url,
        description,
        author,
        original_language: genre
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        genres: genre.iter().cloned().collect(),
        genre,
        status,
        ..manga
    })
}

fn detail(doc: &scraper::Html, label: &str) -> Result<Option<String>, SourceError> {
    let list_sel = parse_selector("dl.inkra-series-detail-list")?;
    let term_sel = parse_selector("dt")?;
    let needle = label.to_lowercase();
    for list in doc.select(&list_sel) {
        let Some(term) = list
            .select(&term_sel)
            .find(|term| jsoup_text(*term).to_lowercase().contains(&needle))
        else {
            continue;
        };
        let value = term.next_siblings().find_map(scraper::ElementRef::wrap);
        return Ok(value.and_then(text_or_null));
    }
    Ok(None)
}

fn uppercase_first(value: &str) -> String {
    let mut chars = value.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + chars.as_str()
    })
}

fn chapters(doc: &scraper::Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = parse_selector("article.inkra-chapter-item")?;
    let mut chapters = Vec::new();
    for item in doc.select(&item_sel) {
        let link = select_first_in(item, "a.inkra-chapter-item__link")?
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let label = select_first_in(item, ".inkra-chapter-item__label")?
            .ok_or_else(|| SourceError::Other("missing chapter label".to_owned()))?;
        chapters.push(SChapter {
            url: without_domain(&abs_url(base, link, "href")),
            name: jsoup_text(label),
            number: Some(ext_common::metadata::chapter_number_string(
                item.attr("data-number")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(f64::NAN),
            )),
            chapter_number: item
                .attr("data-number")
                .and_then(|number| number.trim().parse::<f32>().ok())
                .unwrap_or(-1.0),
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn query_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b' ' => out.push('+'),
            b'"' | b'\'' | b'<' | b'>' | b'#' | b'&' | b'=' | b'+' | b'%' => {
                push_encoded(&mut out, byte);
            }
            0x00..=0x1f | 0x7f..=0xff => push_encoded(&mut out, byte),
            _ => out.push(char::from(byte)),
        }
    }
    out
}

fn push_encoded(out: &mut String, byte: u8) {
    out.push('%');
    let _formatted = std::fmt::Write::write_fmt(out, format_args!("{byte:02X}"));
}

#[async_trait]
impl Source for PointZeroToons {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Ordenar por".to_owned(),
                values: labels(SORT_VALUES),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: labels(STATUS_VALUES),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Tipo".to_owned(),
                values: labels(TYPE_VALUES),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Gênero".to_owned(),
                values: labels(GENRE_VALUES),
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
        self.search_page(page, "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = manga_list_url(page, "updated", "", "", "", "");
        let (doc, base) = self.get_doc(url).await?;
        parse_manga_list(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_page(page, query, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        let chapters = chapters(&doc, &base)?;
        let mut details = parse_manga_details(&doc, &base, manga)?;
        details.initialized = true;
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
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        let image_sel = parse_selector("figure.inkra-reader-page img")?;
        Ok(doc
            .select(&image_sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Page has no image url".to_owned()))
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
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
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
    fn builds_list_urls_for_each_page_and_filter() {
        assert_eq!(
            manga_list_url(1, "popular", "", "", "", ""),
            "https://kitsuneyako.com/manga/?order=popular"
        );
        assert_eq!(
            manga_list_url(2, "popular", "", "", "", ""),
            "https://kitsuneyako.com/manga/page/2/?order=popular"
        );
        assert_eq!(
            manga_list_url(1, "popular", "love", "", "", ""),
            "https://kitsuneyako.com/manga/?order=popular&s=love"
        );
        assert_eq!(
            manga_list_url(1, "title", "ação", "Ongoing", "Manga", "acao"),
            "https://kitsuneyako.com/manga/?order=title&s=a%C3%A7%C3%A3o&status=Ongoing&type=Manga&genre=acao"
        );
    }

    #[test]
    fn uppercases_only_the_first_character() {
        assert_eq!(uppercase_first("manga"), "Manga");
        assert_eq!(uppercase_first("ção"), "Ção");
        assert_eq!(uppercase_first(""), "");
    }
}
