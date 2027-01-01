#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{NaiveDate, TimeZone};
use chrono_tz::Asia::Jakarta;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.spnmanga.com";
const BASE_HOST: &str = "www.spnmanga.com";
const SOURCE_ID: i64 = 8_680_653_475_935_544_022;

const SORTS: [(&str, &str); 4] = [
    ("A → Z", "az"),
    ("Z → A", "za"),
    ("Latest update", "latest"),
    ("Most popular", "popular"),
];

const GENRES: [(&str, &str); 80] = [
    ("All genres", ""),
    ("Action", "action"),
    ("Adventure", "adventure"),
    ("Comedy", "comedy"),
    ("Crime", "crime"),
    ("Drama", "drama"),
    ("Fantasy", "fantasy"),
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

const THEMES: [(&str, &str); 38] = [
    ("All themes", ""),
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

const TYPES: [(&str, &str); 5] = [
    ("All types", ""),
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Comic", "comic"),
];

const FILTER_DEFAULTS: [usize; 5] = [3, 0, 0, 0, 0];

const STATUSES: [(&str, &str); 5] = [
    ("Any status", ""),
    ("Completed", "completed"),
    ("Ongoing", "ongoing"),
    ("Paused", "paused"),
    ("Cancelled", "cancelled"),
];

pub struct SpnManga {
    info: SourceInfo,
    net: Net,
}

impl SpnManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "SpnManga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("SpnManga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn browse_url(page: i32, query: &str, filters: &[FilterChange]) -> Result<String, SourceError> {
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        url.set_path("/browse/");
        {
            let mut pairs = url.query_pairs_mut();
            if !query.trim().is_empty() {
                pairs.append_pair("q", query.trim());
            }
            for (index, (param, options)) in filter_params().into_iter().enumerate() {
                let position = i32::try_from(index).unwrap_or(i32::MAX);
                let state = filters
                    .iter()
                    .find(|change| change.position == position)
                    .and_then(|change| change.select_state)
                    .and_then(|state| usize::try_from(state).ok())
                    .unwrap_or(*FILTER_DEFAULTS.get(index).ok_or_else(|| {
                        SourceError::Other("invalid FILTER_DEFAULTS index".to_owned())
                    })?);
                let value = options.get(state).map(|(_, value)| *value);
                if let Some(value) = value.filter(|value| !value.is_empty()) {
                    pairs.append_pair(param, value);
                }
            }
            pairs.append_pair("page", &page.to_string());
        }
        Ok(url.into())
    }

    fn list_url(page: i32, sort: &str) -> String {
        format!("{BASE_URL}/browse/?sort={sort}&page={page}")
    }

    fn parse_browse(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let item_sel = selector("article.grid-item")?;
        let poster_sel = selector("a.poster")?;
        let name_sel = selector(".grid-item__name")?;
        let image_sel = selector("img")?;
        let next_sel = selector("nav.pagination a[aria-label='Next page'][href]")?;
        let mut mangas = Vec::new();
        for item in doc.select(&item_sel) {
            let poster = item
                .select(&poster_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing a.poster".to_owned()))?;
            let title = item
                .select(&name_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing .grid-item__name".to_owned()))?;
            let thumbnail_url = poster
                .select(&image_sel)
                .next()
                .map(|image| abs_url(base, image, "src"))
                .filter(|url| !url.is_empty());
            mangas.push(SManga {
                url: strip_domain(&abs_url(base, poster, "href")),
                title: Some(title),
                thumbnail_url,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
        })
    }

    fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
        let detail_sel = selector("section.detail")?;
        let title_sel = selector("h1.detail__title")?;
        let cover_sel = selector(".detail__cover img")?;
        let eyebrow_sel = selector(".eyebrow")?;
        let chip_sel = selector(".chips a.chip")?;
        let status_sel = selector(".detail__facts [data-status]")?;
        let synopsis_sel = selector(".detail__syn")?;
        let alt_sel = selector(".detail__alt")?;
        let detail = doc
            .select(&detail_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing section.detail".to_owned()))?;
        let title = detail
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing h1.detail__title".to_owned()))?;
        let thumbnail_url = detail
            .select(&cover_sel)
            .next()
            .map(|image| abs_url(base, image, "src"))
            .filter(|url| !url.is_empty());
        let type_name = detail
            .select(&eyebrow_sel)
            .next()
            .map(jsoup_text)
            .map(|text| text.split("·").next().unwrap_or_default().trim().to_owned());
        let original_language = type_name
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned);
        let mut genres: Vec<String> = type_name.into_iter().collect();
        genres.extend(detail.select(&chip_sel).map(jsoup_text));
        let status = match detail
            .select(&status_sel)
            .next()
            .map(|row| row.attr("data-status"))
        {
            Some(Some("ongoing")) => 1,
            Some(Some("completed")) => 2,
            Some(Some("paused")) => 6,
            Some(Some("cancelled")) => 5,
            _ => 0,
        };
        let synopsis = detail.select(&synopsis_sel).next().map(jsoup_text);
        let alt_titles = detail
            .select(&alt_sel)
            .next()
            .map(jsoup_text)
            .map_or_default(|text| {
                text.split(" · ")
                    .map(str::to_owned)
                    .collect::<Vec<String>>()
            });
        let description = description(synopsis.as_deref(), &alt_titles);
        Ok(SManga {
            title: Some(title),
            thumbnail_url,
            author: meta_value(detail, "Story"),
            artist: meta_value(detail, "Art"),
            original_language,
            alt_titles,
            genre: Some(genres.join(", ")).filter(|genre| !genre.is_empty()),
            genres,
            status,
            description,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            ..SManga::default()
        })
    }

    fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let row_sel = selector("#chapter-list a.chapter-row")?;
        let name_sel = selector(".chapter-row__name")?;
        let time_sel = selector("time")?;
        let mut chapters = Vec::new();
        for row in doc.select(&row_sel) {
            let name = row
                .select(&name_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing .chapter-row__name".to_owned()))?;
            let date = row.select(&time_sel).next().map_or(0, |time| {
                parse_date(time.attr("datetime").unwrap_or_default())
            });
            chapters.push(SChapter {
                url: strip_domain(&abs_url(base, row, "href")),
                name,
                chapter_number: -1.0,
                date_upload: date,
                scanlator: None,
                memo: serde_json::Map::new(),
                ..Default::default()
            });
        }
        Ok(chapters)
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some(BASE_HOST) {
            return Ok(None);
        }
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|segments| segments.filter(|segment| !segment.is_empty()).collect());
        if segments.len() < 3 || *segments.first().ok_or(SourceError::NotFound)? != "leer" {
            return Ok(None);
        }
        let path = format!(
            "/leer/{}/{}/",
            *segments.get(1).ok_or(SourceError::NotFound)?,
            *segments.get(2).ok_or(SourceError::NotFound)?
        );
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{path}")).await?;
        let mut manga = Self::parse_details(&doc, &base)?;
        manga.url = path;
        Ok(Some(manga))
    }

    async fn fetch_update(&self, manga: &SManga) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        Ok(MangaUpdate {
            manga: Self::parse_details(&doc, &base)?,
            chapters: Self::parse_chapters(&doc, &base)?,
            related: None,
        })
    }
}

fn filter_params() -> [(&'static str, &'static [(&'static str, &'static str)]); 5] {
    [
        ("sort", &SORTS),
        ("genre", &GENRES),
        ("theme", &THEMES),
        ("type", &TYPES),
        ("status", &STATUSES),
    ]
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn block(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "dd"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "td"
            | "th"
            | "tr"
            | "ul"
    )
}

fn append_text(element: ElementRef<'_>, output: &mut String) {
    for node in element.children() {
        match node.value() {
            Node::Text(text) => output.push_str(&text.text),
            Node::Element(inner) if inner.name() == "br" => output.push(' '),
            Node::Element(inner) if !matches!(inner.name(), "script" | "style") => {
                let separated = block(inner.name());
                if separated {
                    output.push(' ');
                }
                if let Some(child) = ElementRef::wrap(node) {
                    append_text(child, output);
                }
                if separated {
                    output.push(' ');
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(element, &mut raw);
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            out
        },
    )
}

fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&sel).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn meta_value(detail: ElementRef<'_>, label: &str) -> Option<String> {
    let block_sel = Selector::parse(".meta-block > div").ok()?;
    let key_sel = Selector::parse(".k").ok()?;
    let value_sel = Selector::parse("span:not(.k)").ok()?;
    detail
        .select(&block_sel)
        .find(|row| row.select(&key_sel).next().map(jsoup_text).as_deref() == Some(label))
        .and_then(|row| row.select(&value_sel).next())
        .map(jsoup_text)
}

fn parse_date(date: &str) -> i64 {
    NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .ok()
        .and_then(|date| {
            date.and_hms_opt(0, 0, 0)
                .and_then(|date| Jakarta.from_local_datetime(&date).earliest())
        })
        .map_or(0, |date| date.timestamp_millis())
}

fn escape_markdown(text: &str) -> String {
    let indented = text
        .lines()
        .map(|line| line.trim_start_matches([' ', '\t']))
        .collect::<Vec<&str>>()
        .join("\n");
    let inline: String = indented
        .chars()
        .flat_map(|character| {
            if matches!(character, '\\' | '*' | '_' | '[' | ']' | '<') {
                vec!['\\', character]
            } else {
                vec![character]
            }
        })
        .collect();
    let blocks = inline
        .split('\n')
        .map(escape_block_start)
        .collect::<Vec<String>>()
        .join("\n");
    escape_backticks(&blocks)
}

fn escape_block_start(line: &str) -> String {
    let escaped = || format!("\\{line}");
    if line.starts_with('>') {
        return escaped();
    }
    let hashes = line
        .chars()
        .take_while(|character| *character == '#')
        .count();
    if (1..=6).contains(&hashes) {
        let rest = line.chars().nth(hashes);
        if rest.is_none_or(char::is_whitespace) {
            return escaped();
        }
    }
    if line.starts_with('-') || line.starts_with('+') {
        let rest = line.chars().nth(1);
        if rest.is_none_or(char::is_whitespace) {
            return escaped();
        }
    }
    if line.starts_with("~~~") {
        return escaped();
    }
    if let Some(first) = line.chars().next()
        && matches!(first, '-' | '=' | ':' | '|' | '~')
        && line
            .chars()
            .all(|character| matches!(character, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
    {
        return escaped();
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let mut chars = line.char_indices().skip(digits);
        if let Some((index, marker)) = chars.next()
            && matches!(marker, '.' | ')')
        {
            let rest = line[index + marker.len_utf8()..].chars().next();
            if rest.is_none_or(char::is_whitespace) {
                let mut out = String::with_capacity(line.len() + 1);
                out.push_str(&line[..index]);
                out.push('\\');
                out.push_str(&line[index..]);
                return out;
            }
        }
    }
    line.to_owned()
}

fn escape_backticks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let characters: Vec<char> = text.chars().collect();
    for (index, character) in characters.iter().enumerate() {
        if *character == '`'
            && characters
                .get(index + 1..)
                .is_some_and(|rest| rest.contains(&'`'))
        {
            out.push('\\');
        }
        out.push(*character);
    }
    out
}

fn description(text: Option<&str>, alt_titles: &[String]) -> Option<String> {
    let mut sections: Vec<String> = Vec::new();
    if let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) {
        sections.push(escape_markdown(text));
    }
    let titles: Vec<String> = {
        let mut seen: Vec<String> = Vec::new();
        for title in alt_titles {
            let title = title.trim();
            if !title.is_empty() && !seen.iter().any(|known| known == title) {
                seen.push(title.to_owned());
            }
        }
        seen
    };
    if !titles.is_empty() {
        let lines: Vec<String> = titles
            .iter()
            .map(|title| format!("- {}", escape_markdown(title)))
            .collect();
        sections.push(format!(
            "**{}:**\n{}",
            escape_markdown("Alternative Names"),
            lines.join("\n")
        ));
    }
    Some(sections.join("\n\n")).filter(|description| !description.is_empty())
}

#[async_trait]
impl Source for SpnManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let select = |name: &str, options: &[(&str, &str)], default: i32| Filter::Select {
            name: name.to_owned(),
            values: options
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default,
        };
        Ok(vec![
            select("Sort", &SORTS, 3),
            select("Genre", &GENRES, 0),
            select("Theme", &THEMES, 0),
            select("Type", &TYPES, 0),
            select("Status", &STATUSES, 0),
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
        let (doc, base) = self.get_doc(&Self::list_url(page, "popular")).await?;
        Self::parse_browse(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&Self::list_url(page, "latest")).await?;
        Self::parse_browse(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = self.manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let (doc, base) = self
            .get_doc(&Self::browse_url(page, query, filters)?)
            .await?;
        Self::parse_browse(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_update(&manga).await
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
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let image_sel = selector("img[data-index]")?;
        Ok(doc
            .select(&image_sel)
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
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browse_urls_put_the_query_before_the_page() {
        let filters = [
            FilterChange {
                position: 0,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: 1,
                select_state: Some(2),
                ..FilterChange::default()
            },
        ];
        assert_eq!(
            SpnManga::browse_url(1, " love ", &[]).unwrap_or_default(),
            "https://www.spnmanga.com/browse/?q=love&sort=popular&page=1"
        );
        assert_eq!(
            SpnManga::browse_url(2, "", &filters).unwrap_or_default(),
            "https://www.spnmanga.com/browse/?sort=za&genre=adventure&page=2"
        );
        assert_eq!(
            SpnManga::list_url(3, "latest"),
            "https://www.spnmanga.com/browse/?sort=latest&page=3"
        );
    }

    #[test]
    fn dates_use_the_site_zone() {
        assert_eq!(parse_date("2026-12-02"), 1_796_144_400_000);
        assert_eq!(parse_date("nope"), 0);
    }

    #[test]
    fn markdown_escapes_inline_and_block_markers() {
        assert_eq!(escape_markdown("a*b_c[d]<e>"), "a\\*b\\_c\\[d\\]\\<e>");
        assert_eq!(
            escape_markdown("# h\n- l\n> q\n1. n"),
            "\\# h\n\\- l\n\\> q\n1\\. n"
        );
        assert_eq!(escape_markdown("---"), "\\---");
        assert_eq!(escape_markdown("  * x"), "\\* x");
        assert_eq!(escape_markdown("a `b` c"), "a \\`b` c");
    }

    #[test]
    fn descriptions_join_the_synopsis_and_the_alt_titles() {
        let built = description(
            Some("  Story  "),
            &[" A ".to_owned(), "B".to_owned(), "A".to_owned()],
        );
        assert_eq!(
            built.unwrap_or_default(),
            "Story\n\n**Alternative Names:**\n- A\n- B"
        );
        assert_eq!(description(None, &[]), None);
    }
}
