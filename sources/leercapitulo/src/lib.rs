#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;

use std::fmt::Write as _;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{
    abs_url, base_url, child_text, first_text, last_child_element_text, raw_text, selector,
    strip_domain, text,
};

pub type Clock = std::sync::Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.leercapitulo.co";
const SOURCE_ID: i64 = 5_621_901_596_522_308_538;

const GENRES: &[(&str, &str)] = &[
    ("<Seleccionar>", ""),
    ("Action", "action"),
    ("Adventure", "adventure"),
    ("Boys' Love", "boys-love"),
    ("Comedy", "comedy"),
    ("Crime", "crime"),
    ("Drama", "drama"),
    ("Fantasy", "fantasy"),
    ("Girls' Love", "girls-love"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Isekai", "isekai"),
    ("Magical Girls", "magical-girls"),
    ("Mecha", "mecha"),
    ("Medical", "medical"),
    ("Mystery", "mystery"),
    ("Philosophical", "philosophical"),
    ("Psychological", "psychological"),
    ("Romance", "romance"),
    ("Sci-Fi", "sci-fi"),
    ("Slice of Life", "slice-of-life"),
    ("Sports", "sports"),
    ("Superhero", "superhero"),
    ("Thriller", "thriller"),
    ("Tragedy", "tragedy"),
    ("Wuxia", "wuxia"),
    ("Seinen", "seinen"),
    ("Shounen", "shounen"),
    ("Ecchi", "ecchi"),
    ("Shoujo", "shoujo"),
    ("Mature", "mature"),
    ("Adult", "adult"),
    ("Shounen Ai", "shounen-ai"),
    ("Gender Bender", "gender-bender"),
    ("Shotacon", "shotacon"),
    ("Josei", "josei"),
    ("Yaoi", "yaoi"),
    ("Smut", "smut"),
    ("Ciberpunk", "ciberpunk"),
    ("Vida Escolar", "vida-escolar"),
    ("Realidad Virtual", "realidad-virtual"),
    ("Fantasia", "fantasia"),
    ("Comedia", "comedia"),
    ("Recuentos de la vida", "recuentos-de-la-vida"),
    ("Yuri", "yuri"),
    ("Sobrenatural", "sobrenatural"),
    ("Magia", "magia"),
    ("Tragedia", "tragedia"),
    ("Historia", "historia"),
    ("Guerra", "guerra"),
    ("Misterio", "misterio"),
    ("Policiaco", "policiaco"),
    ("Artes Marciales", "artes-marciales"),
    ("Gore", "gore"),
    ("Superpoderes", "superpoderes"),
    ("Familia", "familia"),
    ("Aventura", "aventura"),
    ("Supervivencia", "supervivencia"),
    ("Demonios", "demonios"),
    ("Realidad", "realidad"),
    ("Telenovela", "telenovela"),
    ("Crimen", "crimen"),
    ("Parodia", "parodia"),
    ("Deporte", "deporte"),
    ("Traps", "traps"),
    ("Militar", "militar"),
    ("Musica", "musica"),
    ("Vampiros", "vampiros"),
    ("Extranjero", "extranjero"),
    ("Oeste", "oeste"),
    ("Shoujo Ai", "shoujo-ai"),
    ("Doujinshi", "doujinshi"),
    ("Psicológico", "psicologico"),
    ("Acción", "accion"),
    ("Ciencia Ficción", "ciencia-ficcion"),
    ("Género Bender", "genero-bender"),
    ("Apocalíptico", "apocaliptico"),
    ("Reencarnación", "reencarnacion"),
    ("Niños", "ninos"),
    ("Lolicon", "lolicon"),
    ("Hentai", "hentai"),
    ("Animación", "animacion"),
];

const THEMES: &[(&str, &str)] = &[
    ("<Seleccionar>", ""),
    ("Aliens", "aliens"),
    ("Animals", "animals"),
    ("Cooking", "cooking"),
    ("Cross-dressing", "cross-dressing"),
    ("Delinquents", "delinquents"),
    ("Demons", "demons"),
    ("Genderswap", "genderswap"),
    ("Ghosts", "ghosts"),
    ("Gyaru", "gyaru"),
    ("Harem", "harem"),
    ("Incest", "incest"),
    ("Loli", "loli"),
    ("Mafia", "mafia"),
    ("Magic", "magic"),
    ("Martial Arts", "martial-arts"),
    ("Military", "military"),
    ("Monster Girls", "monster-girls"),
    ("Monsters", "monsters"),
    ("Music", "music"),
    ("Ninja", "ninja"),
    ("Office Workers", "office-workers"),
    ("Police", "police"),
    ("Post-Apocalyptic", "post-apocalyptic"),
    ("Reincarnation", "reincarnation"),
    ("Reverse Harem", "reverse-harem"),
    ("Samurai", "samurai"),
    ("School Life", "school-life"),
    ("Shota", "shota"),
    ("Supernatural", "supernatural"),
    ("Survival", "survival"),
    ("Time Travel", "time-travel"),
    ("Traditional Games", "traditional-games"),
    ("Vampires", "vampires"),
    ("Video Games", "video-games"),
    ("Villainess", "villainess"),
    ("Virtual Reality", "virtual-reality"),
    ("Zombies", "zombies"),
];

const TYPES: &[(&str, &str)] = &[
    ("<Seleccionar>", ""),
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Comic", "comic"),
];

const STATUSES: &[(&str, &str)] = &[
    ("<Seleccionar>", ""),
    ("Completed", "completed"),
    ("Ongoing", "ongoing"),
    ("Paused", "paused"),
    ("Cancelled", "cancelled"),
];

const SORTS: &[(&str, &str)] = &[("A - Z", "az"), ("Z - A", "za")];

type FilterSpec = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

const FILTER_SPECS: &[FilterSpec] = &[
    ("genre", "Género", GENRES),
    ("theme", "Temática", THEMES),
    ("type", "Tipo", TYPES),
    ("status", "Estado", STATUSES),
    ("sort", "Orden", SORTS),
];

pub struct LeerCapitulo {
    info: SourceInfo,
    net: Net,
}

impl LeerCapitulo {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "LeerCapitulo".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("LeerCapitulo ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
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

fn strip_blank(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn alt_names(raw: &str, title: &str) -> Option<String> {
    let names: Vec<&str> = raw
        .split(" \u{b7} ")
        .filter(|name| !name.trim().is_empty() && *name != title)
        .collect();
    (!names.is_empty()).then(|| names.join(" \u{b7} "))
}

fn filter_value(state: usize, table: &[(&str, &str)]) -> String {
    table
        .get(state.min(table.len().saturating_sub(1)))
        .map_or(String::new(), |(_, value)| (*value).to_owned())
}

fn search_url(query: &str, states: &[usize; 5], page: i32) -> String {
    let mut params: Vec<(&str, String)> = Vec::new();
    if !query.trim().is_empty() {
        params.push(("q", query.to_owned()));
    }
    for (index, (param, _, table)) in FILTER_SPECS.iter().enumerate() {
        let value = filter_value(states.get(index).copied().unwrap_or_default(), table);
        if !value.is_empty() {
            params.push((*param, value));
        }
    }
    if page > 1 {
        params.push(("page", page.to_string()));
    }
    let mut url = format!("{BASE_URL}/manga/");
    let mut first = true;
    for (name, value) in params {
        url.push(if first { '?' } else { '&' });
        first = false;
        url.push_str(&encode_query_component(name));
        url.push('=');
        url.push_str(&encode_query_component(&value));
    }
    url
}

fn encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for &byte in raw.as_bytes() {
        let keep = matches!(
            byte,
            b'A'..=b'Z'
                | b'a'..=b'z'
                | b'0'..=b'9'
                | b'-'
                | b'.'
                | b'_'
                | b'~'
                | b'!'
                | b'$'
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b','
                | b';'
                | b':'
                | b'@'
                | b'/'
                | b'?'
                | b'['
                | b']'
                | b'{'
                | b'}'
                | b'|'
                | b'\\'
                | b'^'
                | b'`'
        );
        if keep {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn filter_states(filters: &[FilterChange]) -> [usize; 5] {
    let mut states = [0usize; 5];
    for change in filters {
        if let Some(index) = change
            .position
            .checked_sub(1)
            .and_then(|index| usize::try_from(index).ok())
            && let Some(slot) = states.get_mut(index)
            && let Some(state) = change
                .select_state
                .and_then(|value| usize::try_from(value).ok())
        {
            *slot = state;
        }
    }
    states
}

fn card_list(
    doc: &Html,
    base: &Url,
    item_css: &str,
    title_css: &str,
) -> Result<Vec<SManga>, SourceError> {
    let items = selector(item_css)?;
    let link_sel = selector(title_css)?;
    let image_sel = selector("img")?;
    let mut mangas = Vec::new();
    for item in doc.select(&items) {
        let link = item
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other(format!("missing {title_css} in {item_css}")))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(text(link)),
            thumbnail_url: item
                .select(&image_sel)
                .next()
                .map(|image| abs_url(base, image, "src")),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

fn html_to_status(value: Option<&str>) -> i32 {
    match value {
        Some("Ongoing") => STATUS_ONGOING,
        Some("Paused") => STATUS_ON_HIATUS,
        Some("Completed") => STATUS_COMPLETED,
        Some("Cancelled") => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    }
}

fn parse_day(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    chrono::NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").map_or(0, |date| {
        date.and_hms_opt(0, 0, 0)
            .map_or(0, |time| time.and_utc().timestamp_millis())
    })
}

fn fact(doc: &Html, label: &str) -> Option<String> {
    let items = selector(".lc-facts li").ok()?;
    doc.select(&items)
        .find(|item| child_text(*item, ".k").as_deref() == Some(label))
        .and_then(last_child_element_text)
}

fn parse_manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = first_text(doc, "h1")
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let thumbnail_url = selector(".lc-cover-lg img")
        .ok()
        .and_then(|sel| doc.select(&sel).next())
        .map(|image| abs_url(base, image, "src"));
    let alt = first_text(doc, "h1 + p.lc-muted").and_then(|raw| alt_names(&raw, &title));

    let mut description = String::new();
    if let Ok(sel) = selector("#sinopsis p:not(.lc-muted)")
        && let Some(paragraph) = doc.select(&sel).next()
        && let Some(body) = strip_blank(&raw_text(paragraph))
    {
        description.push_str(&body);
    }
    if let Some(names) = alt.as_deref().and_then(strip_blank) {
        if !description.is_empty() {
            description.push_str("\n\n");
        }
        description.push_str("Alt name(s): ");
        description.push_str(&names);
    }

    let genre = selector("a.badge[href^='/manga/?genre='], a.badge[href^='/manga/?theme=']")
        .map_or_default(|sel| doc.select(&sel).map(text).collect::<Vec<_>>().join(", "));

    let status = fact(doc, "Estado");

    Ok(SManga {
        url: String::new(),
        title: Some(title),
        thumbnail_url,
        artist: fact(doc, "Dibujo"),
        author: fact(doc, "Autor"),
        alt_titles: first_text(doc, "h1 + p.lc-muted")
            .map_or_else(Vec::new, |v| v.split(" · ").map(str::to_owned).collect()),
        description: Some(description),
        genre: Some(genre),
        status: html_to_status(status.as_deref()),
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let rows = selector("a.lc-chapter-row")?;
    let mut chapters = Vec::new();
    for row in doc.select(&rows) {
        let name = child_text(row, ".n")
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, row, "href")),
            name,
            date_upload: parse_day(child_text(row, ".d").as_deref()),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

#[async_trait]
impl Source for LeerCapitulo {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = vec![Filter::Header {
            name: "Los filtros se pueden combinar con la búsqueda por texto.".to_owned(),
        }];
        filters.extend(FILTER_SPECS.iter().map(|(_, name, table)| Filter::Select {
            name: (*name).to_owned(),
            values: table.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        }));
        Ok(filters)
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
        let (doc, base) = self.get_doc(format!("{BASE_URL}/")).await?;
        Ok(MangasPage {
            mangas: card_list(&doc, &base, ".lc-slide", "a.lc-slide-name")?,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}/")).await?;
        Ok(MangasPage {
            mangas: card_list(&doc, &base, "article.lc-release", "a.lc-release-title")?,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let states = filter_states(filters);
        let (doc, base) = self.get_doc(search_url(query, &states, page)).await?;
        let next = selector("a.page-link[rel=next]")?;
        Ok(MangasPage {
            mangas: card_list(&doc, &base, "article.lc-card", "a.lc-card-name")?,
            has_next_page: doc.select(&next).next().is_some(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(Self::manga_url(&manga)).await?;
        let details = parse_manga_details(&doc, &base)?;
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        let images = selector("#lcPages img[data-src]")?;
        Ok(doc
            .select(&images)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "data-src")),
                music_key: None,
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

    #[test]
    fn search_url_follows_the_filter_order() {
        assert_eq!(
            search_url("love", &[0; 5], 1),
            "https://www.leercapitulo.co/manga/?q=love&sort=az"
        );
        assert_eq!(
            search_url("love", &[0; 5], 2),
            "https://www.leercapitulo.co/manga/?q=love&sort=az&page=2"
        );
        assert_eq!(
            search_url("", &[1, 0, 0, 0, 0], 1),
            "https://www.leercapitulo.co/manga/?genre=action&sort=az"
        );
        assert_eq!(
            search_url("", &[0, 3, 2, 1, 1], 3),
            "https://www.leercapitulo.co/manga/?theme=cooking&type=manhwa&status=completed&sort=za&page=3"
        );
    }

    #[test]
    fn query_components_are_encoded_like_the_http_client() {
        assert_eq!(encode_query_component("a b"), "a%20b");
        assert_eq!(encode_query_component("a+b"), "a+b");
        assert_eq!(encode_query_component("100%"), "100%25");
        assert_eq!(encode_query_component("ñ"), "%C3%B1");
    }

    #[test]
    fn dates_are_parsed_as_utc_days() {
        assert_eq!(parse_day(Some("2026-12-06")), 1_796_515_200_000);
        assert_eq!(parse_day(Some(" 1970-01-01 ")), 0);
        assert_eq!(parse_day(Some("not a date")), 0);
        assert_eq!(parse_day(None), 0);
    }

    #[test]
    fn alternative_names_drop_the_title_and_blank_entries() {
        assert_eq!(
            alt_names("A \u{b7} B \u{b7}  \u{b7} Title", "Title").as_deref(),
            Some("A \u{b7} B")
        );
        assert_eq!(alt_names("Title", "Title"), None);
    }
}
