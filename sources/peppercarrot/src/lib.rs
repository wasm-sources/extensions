#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use chrono::{NaiveDate, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 279_282_683_217_001_983;
const BASE_URL: &str = "https://www.peppercarrot.com";
const TITLE: &str = "Pepper&Carrot";
const AUTHOR: &str = "David Revoy";
const PREF_HI_RES: &str = "HI_RES";
const DEFAULT_LOCALE: &str = "en";

const ARTWORKS: &[&str] = &[
    "artworks",
    "wallpapers",
    "sketchbook",
    "misc",
    "book-publishing",
    "comissions",
    "eshop",
    "framasoft",
    "press",
    "references",
    "wiki",
];

const LANG_COVER: &str = "https://www.peppercarrot.com/0_sources/0ther/artworks/low-res/2016-02-24_vertical-cover_remake_by-David-Revoy.jpg";
const PRESS_COVER: &str =
    "https://www.peppercarrot.com/0_sources/0ther/press/low-res/2015-10-12_logo_by-David-Revoy.jpg";
const MINI_COVER: &str = "https://www.peppercarrot.com/0_sources/0ther/artworks/low-res/2018-11-22_vertical-cover-book-three_by-David-Revoy.jpg";
const MINI_DESCRIPTION: &str = "A webcomic series featuring short stories set in the enchanting world of Pepper&Carrot. With its playful humor and whimsical tales, this collection of gag strips is perfect for audiences of all ages.";

#[derive(Default)]
struct Prefs {
    hi_res: bool,
    lang: Vec<String>,
    last_updated: i64,
    lang_data: Vec<LangData>,
}

#[derive(Clone)]
struct LangData {
    key: String,
    name: String,
    progress: String,
    translators: String,
    title: Option<String>,
}

#[derive(Deserialize)]
struct LangDto {
    translators: Vec<String>,
    local_name: String,
    iso_code: String,
}

#[derive(Deserialize)]
struct EpisodeDto {
    translated_languages: Vec<String>,
}

struct Lang {
    key: String,
    name: String,
    code: String,
    translators: String,
    translated_count: usize,
}

pub struct Peppercarrot {
    info: SourceInfo,
    net: Net,
    prefs: Mutex<Prefs>,
    date_regex: Regex,
}

impl Peppercarrot {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: TITLE.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("{TITLE} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            prefs: Mutex::new(Prefs::default()),
            #[expect(clippy::expect_used, reason = "constant valid date regex")]
            date_regex: Regex::new(r"\d{4}-\d{2}-\d{2}").expect("static date regex"),
        }
    }

    fn prefs(&self) -> Result<MutexGuard<'_, Prefs>, SourceError> {
        self.prefs
            .lock()
            .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))
    }

    fn find_lang(&self, key: &str) -> Result<LangData, SourceError> {
        self.prefs()?
            .lang_data
            .iter()
            .find(|data| data.key == key)
            .cloned()
            .ok_or_else(|| SourceError::Other("null".to_owned()))
    }

    async fn fetch(&self, url: &str) -> Result<String, SourceError> {
        Ok(self.net.send(Request::get(url)).await?.success()?.text())
    }

    async fn update_lang_data(&self) -> Result<(), SourceError> {
        let last_updated = self
            .fetch(&format!("{BASE_URL}/0_sources/last_updated.txt"))
            .await?
            .split('\n')
            .next()
            .unwrap_or_default()
            .parse::<i64>()
            .map_err(|error| SourceError::Other(error.to_string()))?;

        if last_updated <= self.prefs()?.last_updated {
            return Ok(());
        }

        let episodes: Vec<EpisodeDto> = serde_json::from_str(
            &self
                .fetch(&format!("{BASE_URL}/0_sources/episodes.json"))
                .await?,
        )
        .map_err(|error| SourceError::Other(error.to_string()))?;
        let total = episodes.len();
        let mut translated: HashMap<String, usize> = HashMap::new();
        for language in episodes
            .iter()
            .flat_map(|episode| &episode.translated_languages)
        {
            *translated.entry(language.clone()).or_default() += 1;
        }

        let titles = self.fetch_titles().await;
        let langs: HashMap<String, LangDto> = serde_json::from_str(
            &self
                .fetch(&format!("{BASE_URL}/0_sources/langs.json"))
                .await?,
        )
        .map_err(|error| SourceError::Other(error.to_string()))?;

        let mut langs: Vec<Lang> = langs
            .into_iter()
            .map(|(key, dto)| Lang {
                name: dto.local_name,
                code: if dto.iso_code.is_empty() {
                    key.clone()
                } else {
                    dto.iso_code
                },
                translators: dto.translators.join(", "),
                translated_count: translated.get(&key).copied().unwrap_or(0),
                key,
            })
            .filter(|lang| lang.translated_count > 0)
            .collect();
        langs.sort_by(|left, right| {
            right
                .translated_count
                .cmp(&left.translated_count)
                .then_with(|| right.key.cmp(&left.key))
        });
        langs.sort_by(|left, right| left.code.cmp(&right.code));

        let mut prefs = self.prefs()?;
        prefs.last_updated = last_updated;
        if prefs.lang.is_empty() {
            prefs.lang = vec![DEFAULT_LOCALE.to_owned()];
        }
        prefs.lang_data = langs
            .into_iter()
            .map(|lang| LangData {
                progress: format!("{}/{total} translated", lang.translated_count),
                title: titles
                    .as_ref()
                    .and_then(|titles| titles.get(&lang.key).cloned()),
                key: lang.key,
                name: lang.name,
                translators: lang.translators,
            })
            .collect();
        drop(prefs);
        Ok(())
    }

    async fn fetch_titles(&self) -> Option<HashMap<String, String>> {
        let text = self
            .fetch("https://framagit.org/search?project_id=76196&search=core/mod-header.php:4")
            .await
            .ok()?;
        let document = Html::parse_document(&text);
        let results = document.select(&selector(".search-results")).next()?;
        let mut titles: HashMap<String, String> = HashMap::new();
        for file in results.children().filter_map(ElementRef::wrap) {
            let filename = own_text(file.select(&selector("strong")).next()?);
            if !has_extension(&filename, "po") || !filename.starts_with("po/") || filename.len() < 7
            {
                continue;
            }
            let lang = &filename[3..filename.len() - 3];
            let lines: Vec<ElementRef<'_>> = file.select(&selector(".line")).collect();
            for (index, line) in lines.iter().enumerate() {
                if own_text(*line) != "msgid \"Pepper&amp;Carrot\"" {
                    continue;
                }
                if let Some(next) = lines.get(index + 1) {
                    let raw = own_text(*next);
                    let title = raw.trim_start_matches("msgstr \"").trim_end_matches('"');
                    let unescaped = unescape_html_entities(title).trim().to_owned();
                    if !unescaped.is_empty() && unescaped != TITLE {
                        titles.insert(lang.to_owned(), unescaped);
                    }
                }
                break;
            }
        }
        let mut by_value: HashMap<String, Vec<String>> = HashMap::new();
        for (lang, title) in &titles {
            by_value
                .entry(title.clone())
                .or_default()
                .push(lang.clone());
        }
        for (title, mut languages) in by_value {
            if languages.len() == 1 {
                continue;
            }
            languages.sort();
            for lang in languages {
                titles.insert(lang.clone(), format!("{title} ({})", lang.to_uppercase()));
            }
        }
        Some(titles)
    }

    fn build_filters(prefs: &Prefs) -> Vec<Filter> {
        if prefs.lang_data.is_empty() {
            return vec![Filter::Header {
                name: "Tap 'Reset' to load languages".to_owned(),
            }];
        }
        let mut filters = vec![Filter::Header {
            name: "Languages".to_owned(),
        }];
        filters.extend(prefs.lang_data.iter().map(|data| Filter::CheckBox {
            name: format!("{} ({})", data.name, data.progress),
            default: prefs.lang.contains(&data.key),
        }));
        filters
    }

    fn to_smanga(data: &LangData) -> SManga {
        let title = data.title.clone().unwrap_or_else(|| {
            if data.key == "en" {
                TITLE.to_owned()
            } else {
                format!("{TITLE} ({})", data.key.to_uppercase())
            }
        });
        SManga {
            url: data.key.clone(),
            title: Some(title),
            artist: None,
            author: Some(AUTHOR.to_owned()),
            description: Some(format!(
                "Language: {}\nTranslators: {}",
                data.name, data.translators
            )),
            genre: None,
            status: 1,
            thumbnail_url: Some(LANG_COVER.to_owned()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }

    fn mini_entry(data: &LangData) -> SManga {
        let title = if data.key == "en" {
            "Mini Fantasy Theater".to_owned()
        } else {
            format!("Mini Fantasy Theater ({})", data.key.to_uppercase())
        };
        SManga {
            url: format!("miniFantasyTheater#{}", data.key),
            title: Some(title),
            artist: None,
            author: Some(AUTHOR.to_owned()),
            description: Some(MINI_DESCRIPTION.to_owned()),
            genre: None,
            status: 1,
            thumbnail_url: Some(MINI_COVER.to_owned()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }

    fn artwork_entry(key: &str) -> SManga {
        SManga {
            url: format!("#{key}"),
            title: Some(artwork_title(key)),
            artist: None,
            author: Some(AUTHOR.to_owned()),
            description: None,
            genre: None,
            status: 1,
            thumbnail_url: Some(PRESS_COVER.to_owned()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }

    fn manga_url(manga: &SManga) -> String {
        let key = &manga.url;
        if let Some(artwork) = key.strip_prefix('#') {
            format!("{BASE_URL}/en/files/{artwork}.html")
        } else if key.starts_with("miniFantasyTheater") {
            let lang_key = key.split_once('#').map_or("", |(_, rest)| rest);
            format!("{BASE_URL}/{lang_key}/webcomics/miniFantasyTheater.html")
        } else {
            format!("{BASE_URL}/{key}/webcomics/peppercarrot.html")
        }
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    fn details(&self, key: &str) -> Result<SManga, SourceError> {
        if let Some(artwork) = key.strip_prefix('#') {
            return Ok(Self::artwork_entry(artwork));
        }
        if key.starts_with("miniFantasyTheater") {
            let lang_key = key.split_once('#').map_or("", |(_, rest)| rest);
            return Ok(Self::mini_entry(&self.find_lang(lang_key)?));
        }
        Ok(Self::to_smanga(&self.find_lang(key)?))
    }

    async fn chapters(&self, key: &str) -> Result<Vec<SChapter>, SourceError> {
        let list_url = if let Some(artwork) = key.strip_prefix('#') {
            format!("{BASE_URL}/0_sources/0ther/{artwork}/low-res/")
        } else if key.starts_with("miniFantasyTheater") {
            let lang_key = key.split_once('#').map_or("", |(_, rest)| rest);
            format!("{BASE_URL}/{lang_key}/webcomics/miniFantasyTheater.html")
        } else {
            format!("{BASE_URL}/{key}/webcomics/peppercarrot.html")
        };
        let response = self.net.send(Request::get(&list_url)).await?.success()?;
        if first_path_segment(&response.url) == Some("0_sources") {
            return Ok(self.parse_artwork(&response));
        }
        let document = Html::parse_document(&response.text());
        let figures: Vec<ElementRef<'_>> = document.select(&selector("figure")).collect();
        let total = figures.len();
        Ok(figures
            .into_iter()
            .enumerate()
            .filter(|(_, figure)| has_class(*figure, "translated"))
            .filter_map(|(index, figure)| {
                let anchor = figure.select(&selector("a")).next()?;
                let image = figure.select(&selector("img")).next()?;
                let name = chapter_name(image.attr("title").unwrap_or_default());
                let date_upload = figure
                    .select(&selector("figcaption"))
                    .next()
                    .map(|caption| jsoup_text(caption))
                    .and_then(|text| self.date_regex.find(&text).map(|m| m.as_str().to_owned()))
                    .and_then(|date| parse_date(&date))
                    .unwrap_or(0);
                Some(SChapter {
                    url: anchor
                        .attr("href")
                        .unwrap_or_default()
                        .trim_start_matches(BASE_URL)
                        .to_owned(),
                    name: name.to_owned(),
                    number: Some((total - index).to_string()),
                    chapter_number: chapter_number(total - index),
                    scanlator: None,
                    date_upload,
                    memo: serde_json::Map::new(),
                    ..Default::default()
                })
            })
            .collect())
    }

    fn parse_artwork(&self, response: &Response) -> Vec<SChapter> {
        let base_dir = response.url.trim_start_matches(BASE_URL);
        let document = Html::parse_document(&response.text());
        let links: Vec<ElementRef<'_>> = document.select(&selector("a")).collect();
        links
            .into_iter()
            .rev()
            .filter_map(|link| {
                let filename = link.attr("href").unwrap_or_default();
                if !has_extension(filename, "jpg") {
                    return None;
                }
                let file = filename
                    .trim_end_matches(".jpg")
                    .trim_end_matches("_by-David-Revoy");
                let (stripped, date) = if file.len() >= 10 && self.date_regex.is_match(&file[..10])
                {
                    (&file[10..], parse_date(&file[..10]).unwrap_or(0))
                } else {
                    (file, sibling_date(&link, &self.date_regex))
                };
                Some(SChapter {
                    url: format!("{base_dir}{filename}"),
                    name: artwork_name(stripped),
                    chapter_number: -2.0,
                    scanlator: None,
                    date_upload: date,
                    memo: serde_json::Map::new(),
                    ..Default::default()
                })
            })
            .collect()
    }

    fn save_from(prefs: &mut Prefs, filters: &[FilterChange]) {
        let keys: Vec<&str> = prefs
            .lang_data
            .iter()
            .map(|data| data.key.as_str())
            .collect();
        let selected: Vec<String> = filters
            .iter()
            .filter(|change| change.check_box_state == Some(true))
            .filter_map(|change| {
                usize::try_from(change.position)
                    .ok()
                    .and_then(|position| position.checked_sub(1))
                    .and_then(|index| keys.get(index))
                    .map(|key| (*key).to_owned())
            })
            .collect();
        if selected.is_empty() {
            return;
        }
        let mut result: Vec<String> = prefs
            .lang
            .iter()
            .filter(|key| selected.contains(key))
            .cloned()
            .collect();
        for key in selected {
            if !result.contains(&key) {
                result.push(key);
            }
        }
        prefs.lang = result;
    }
}

fn selector(css: &str) -> Selector {
    #[expect(clippy::expect_used, reason = "constant valid selector")]
    Selector::parse(css).expect("static selector")
}

fn has_class(element: ElementRef<'_>, class: &str) -> bool {
    element
        .value()
        .attr("class")
        .is_some_and(|classes| classes.split_whitespace().any(|name| name == class))
}

fn first_path_segment(url: &str) -> Option<&str> {
    url.split("://").nth(1)?.split('/').nth(1)
}

fn append_normalized(out: &mut String, text: &str) {
    let mut in_space = out.is_empty();
    for character in text.chars() {
        if character.is_ascii_whitespace() {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(character);
            in_space = false;
        }
    }
}

fn push_space(out: &mut String) {
    if !out.ends_with(' ') && !out.is_empty() {
        out.push(' ');
    }
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for node in element.descendants() {
        match node.value() {
            Node::Text(text) => append_normalized(&mut raw, &text.text),
            Node::Element(inner) if inner.name() == "br" || is_block(inner.name()) => {
                push_space(&mut raw);
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    raw.trim().to_owned()
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "div"
            | "dl"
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
            | "ul"
    )
}

fn own_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for child in element.children() {
        match child.value() {
            Node::Text(text) => raw.push_str(&text.text),
            Node::Element(inner) if inner.name() == "br" => raw.push(' '),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn sibling_date(link: &ElementRef<'_>, date_regex: &Regex) -> i64 {
    let Some(sibling) = link.next_sibling() else {
        return 0;
    };
    let Node::Text(text) = sibling.value() else {
        return 0;
    };
    date_regex
        .find(&text.text)
        .and_then(|found| parse_date(found.as_str()))
        .unwrap_or(0)
}

fn chapter_name(title: &str) -> &str {
    if let Some(position) = title.rfind('（') {
        title[..position].trim_end()
    } else {
        title
            .rsplit_once('(')
            .map_or(title, |(before, _)| before)
            .trim_end()
    }
}

fn artwork_title(key: &str) -> String {
    match key {
        "comissions" => "Commissions".to_owned(),
        "eshop" => "Shop".to_owned(),
        other => uppercase_first(other),
    }
}

fn artwork_name(file: &str) -> String {
    let normalized = file.replace(['_', '-'], " ");
    uppercase_first(normalized.trim())
}

fn has_extension(name: &str, extension: &str) -> bool {
    std::path::Path::new(name)
        .extension()
        .is_some_and(|actual| actual == extension)
}

fn uppercase_first(value: &str) -> String {
    let mut chars = value.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + chars.as_str()
    })
}

fn chapter_number(number: usize) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "chapter numbers are small counts"
    )]
    let value = number as f32;
    value
}

fn parse_date(text: &str) -> Option<i64> {
    let mut parts = text.split('-');
    let year = parts.next()?.parse::<i32>().ok()?;
    let month = parts.next()?.parse::<u32>().ok()?;
    let day = parts.next()?.parse::<u32>().ok()?;
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    Some(
        Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0)?)
            .timestamp_millis(),
    )
}

fn unescape_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    Html::parse_fragment(input).root_element().text().collect()
}

#[async_trait]
impl Source for Peppercarrot {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let prefs = self.prefs()?;
        Ok(Self::build_filters(&prefs))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let hi_res = self.prefs()?.hi_res;
        Ok(vec![Preference::SwitchPreference {
            key: Some(PREF_HI_RES.to_owned()),
            title: Some("High resolution images".to_owned()),
            summary: Some(
                "Changes will not be applied to images that are already cached or downloaded until you clear the chapter cache or delete the chapter download."
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(hi_res),
            default: false,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(hi_res) = value
        {
            self.prefs()?.hi_res = hi_res;
        }
        self.preferences().await
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.update_lang_data().await?;
        let prefs = self.prefs()?;
        if prefs.lang.is_empty() {
            return Err(SourceError::Other(
                "Please select language in the filter".to_owned(),
            ));
        }
        let mut mangas = Vec::new();
        for key in &prefs.lang {
            let data = prefs
                .lang_data
                .iter()
                .find(|data| &data.key == key)
                .ok_or_else(|| SourceError::Other("null".to_owned()))?;
            mangas.push(Self::to_smanga(data));
        }
        for key in &prefs.lang {
            let data = prefs
                .lang_data
                .iter()
                .find(|data| &data.key == key)
                .ok_or_else(|| SourceError::Other("null".to_owned()))?;
            mangas.push(Self::mini_entry(data));
        }
        drop(prefs);
        mangas.extend(ARTWORKS.iter().map(|key| Self::artwork_entry(key)));
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.is_empty() {
            return Err(SourceError::Other("No search".to_owned()));
        }
        {
            let mut prefs = self.prefs()?;
            Self::save_from(&mut prefs, filters);
        }
        self.popular(page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.update_lang_data().await?;
        let updated_manga = if fetch_details {
            self.details(&manga.url)?
        } else {
            manga.clone()
        };
        let updated_chapters = if fetch_chapters {
            self.chapters(&manga.url).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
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
        if has_extension(&chapter.url, "jpg") {
            return Ok(vec![Page {
                index: 0,
                url: String::new(),
                image_url: Some(format!("{BASE_URL}{}", chapter.url)),
                music_key: None,
            }]);
        }
        let response = self
            .net
            .send(Request::get(Self::chapter_url(chapter)))
            .await?
            .success()?;
        let document = Html::parse_document(&response.text());
        let mut urls: Vec<String> = Vec::new();
        for css in [".webcomic-page img", ".mft-cv-image"] {
            urls.extend(
                document
                    .select(&selector(css))
                    .filter_map(|element| element.attr("src").map(str::to_owned)),
            );
        }
        let mut all = Vec::new();
        if let Some(first) = urls.first()
            && !first.to_lowercase().contains("minifantasytheater")
        {
            all.push(first.replace("P00.jpg", ".jpg"));
        }
        all.extend(urls);
        Ok(all
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let url = if self.prefs()?.hi_res {
            url.replace("/low-res/", "/hi-res/")
        } else {
            url
        };
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    fn parses_iso_dates_at_utc_midnight() {
        assert_eq!(parse_date("2025-11-12"), Some(1_762_905_600_000));
        assert_eq!(parse_date("2025-13-01"), None);
        assert_eq!(parse_date("not a date"), None);
    }

    #[test]
    fn strips_the_published_suffix_from_image_titles() {
        assert_eq!(
            chapter_name("Episode 39: The Tavern (click to open the episode)"),
            "Episode 39: The Tavern"
        );
        assert_eq!(
            chapter_name("Episode 12: The Battle （中文）"),
            "Episode 12: The Battle"
        );
        assert_eq!(chapter_name("No Suffix"), "No Suffix");
    }

    #[test]
    fn builds_artwork_names_and_titles() {
        assert_eq!(artwork_title("comissions"), "Commissions");
        assert_eq!(artwork_title("eshop"), "Shop");
        assert_eq!(artwork_title("book-publishing"), "Book-publishing");
        assert_eq!(
            artwork_name("2014-10-14_the-castle_by-David-Revoy"),
            "2014 10 14 the castle by David Revoy"
        );
    }

    #[test]
    fn unescapes_double_encoded_titles() {
        assert_eq!(unescape_html_entities("Don&#039;t &amp; Go"), "Don't & Go");
        assert_eq!(unescape_html_entities("Plain"), "Plain");
    }
}
