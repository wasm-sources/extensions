#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::NaiveDate;
use chrono_tz::America::New_York;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Html;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{info, jsoup_text, page_images, parse_selector};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://yaoihavenreborn.com";
const SOURCE_ID: i64 = 538_861_751_925_275_125;
const IN_PROGRESS: &str = "inProgress";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

static ENTRY_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\{[^{}]*\}").ok());
static FIELD_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\w+): '((?:[^'\\]|\\.)*)'").ok());
static JS_ESCAPE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\\(u[0-9A-Fa-f]{4}|.)").ok());
static PAGE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\bpage: ([0-9]+),").ok());
static PAGES_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\bpages: ([0-9]+),").ok());
static DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([A-Za-z]+)\.? ([0-9]{1,2}), ([0-9]{4})").ok());

const LANGUAGES: &[(&str, &str)] = &[
    ("All", ""),
    ("English", "ENG"),
    ("Japanese", "JPN"),
    ("Chinese", "CHI"),
    ("Korean", "KOR"),
    ("Spanish", "SPA"),
    ("French", "FRE"),
    ("German", "GER"),
    ("Portuguese", "POR"),
    ("Italian", "ITA"),
    ("Russian", "RUS"),
    ("No Language", "ZZZ"),
];

const COLORS: &[(&str, &str)] = &[
    ("All", ""),
    ("Color only", "1"),
    ("Black and white only", "0"),
];

const TAG_MATCHES: &[(&str, &str)] = &[("All of them", "all"), ("Any of them", "any")];

pub struct YaoiHavenReborn {
    info: SourceInfo,
    net: Net,
}

impl YaoiHavenReborn {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Yaoi Haven Reborn".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Yaoi Haven Reborn ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn list_url(page: i32) -> String {
        if page > 1 {
            format!("{BASE_URL}/doujinshi/?page={page}")
        } else {
            format!("{BASE_URL}/doujinshi/")
        }
    }

    async fn get_doujinshi(&self, url: &str) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_document(&response.text());
        let script = script_data(&doc)?;
        parse_list(&script, &base)
    }

    async fn details_page(&self, url: &str) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }
}

fn script_data(doc: &Html) -> Result<String, SourceError> {
    let selector = parse_selector("script")?;
    doc.select(&selector)
        .map(|script| script.text().collect::<String>())
        .find(|data| data.to_lowercase().contains("doujinshi: ["))
        .ok_or_else(|| SourceError::Other("No doujinshi list in the page".to_owned()))
}

fn parse_list(script: &str, base: &Url) -> Result<MangasPage, SourceError> {
    let body = script
        .split_once("doujinshi: [")
        .map_or(script, |(_, rest)| rest);
    let body = body.split_once("pages:").map_or(body, |(before, _)| before);
    let mut mangas = Vec::new();
    if let Some(entries) = ENTRY_RE.as_ref() {
        for entry in entries.find_iter(body) {
            let value = entry.as_str();
            let fields = parse_fields(value);
            let slug = fields
                .get("slug")
                .ok_or_else(|| SourceError::Other("List entry without a slug".to_owned()))?;
            let title = fields
                .get("name")
                .ok_or_else(|| SourceError::Other("List entry without a name".to_owned()))?;
            let thumbnail_url = fields
                .get("coverImage")
                .and_then(|cover| base.join(cover).ok())
                .map(Into::into);
            let mut memo = Map::new();
            memo.insert(
                IN_PROGRESS.to_owned(),
                Value::from(value.contains("inProgress: true")),
            );
            mangas.push(SManga {
                url: format!("/doujinshi/{slug}/"),
                title: Some(title.clone()),
                artist: None,
                author: fields.get("artist").cloned(),
                description: None,
                genre: None,
                status: 0,
                thumbnail_url,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo,
                ..Default::default()
            });
        }
    }
    let page = capture_int(PAGE_RE.as_ref(), script, "No page number in the list")?;
    let pages = capture_int(PAGES_RE.as_ref(), script, "No page count in the list")?;
    Ok(MangasPage {
        mangas,
        has_next_page: page < pages,
    })
}

fn capture_int(regex: Option<&Regex>, text: &str, message: &str) -> Result<i32, SourceError> {
    regex
        .and_then(|regex| regex.captures(text))
        .and_then(|captures| captures.get(1))
        .and_then(|value| value.as_str().parse::<i32>().ok())
        .ok_or_else(|| SourceError::Other(message.to_owned()))
}

fn parse_fields(entry: &str) -> HashMap<String, String> {
    let mut fields = HashMap::new();
    if let Some(regex) = FIELD_RE.as_ref() {
        for captures in regex.captures_iter(entry) {
            let (Some(name), Some(value)) = (captures.get(1), captures.get(2)) else {
                continue;
            };
            fields.insert(name.as_str().to_owned(), unescape_js(value.as_str()));
        }
    }
    fields
}

fn unescape_js(text: &str) -> String {
    let Some(regex) = JS_ESCAPE_RE.as_ref() else {
        return text.to_owned();
    };
    regex
        .replace_all(text, |captures: &regex::Captures<'_>| {
            let escaped = captures.get(1).map_or_default(|value| value.as_str());
            if escaped.len() == 5 {
                u32::from_str_radix(&escaped[1..], 16)
                    .ok()
                    .and_then(char::from_u32)
                    .map_or_else(|| escaped.to_owned(), String::from)
            } else {
                escaped.to_owned()
            }
        })
        .into_owned()
}

fn parse_date(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    let Some(captures) = DATE_RE.as_ref().and_then(|regex| regex.captures(text)) else {
        return 0;
    };
    let month = captures
        .get(1)
        .map_or_default(|value| value.as_str().chars().take(3).collect::<String>());
    let day = captures.get(2).map_or_default(|value| value.as_str());
    let year = captures.get(3).map_or_default(|value| value.as_str());
    let parsed = NaiveDate::parse_from_str(&format!("{month} {day} {year}"), "%b %d %Y");
    let Ok(date) = parsed else {
        return 0;
    };
    let Some(local) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    local
        .and_local_timezone(New_York)
        .earliest()
        .map_or(0, |instant| instant.timestamp_millis())
}

fn in_progress(memo: &Map<String, Value>) -> Option<bool> {
    memo.get(IN_PROGRESS).and_then(Value::as_bool)
}

fn parse_details(doc: &Html, base: &Url, path: &str) -> Result<SManga, SourceError> {
    let title_selector = parse_selector("h1.text-h5")?;
    let title = doc
        .select(&title_selector)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("No title in the page".to_owned()))?;
    let chip_selector = parse_selector("v-chip[href]")?;
    let genre: Vec<String> = doc
        .select(&chip_selector)
        .filter(|chip| chip.attr("href").unwrap_or_default().contains("tags="))
        .map(jsoup_text)
        .collect();
    let images = page_images(doc, base);
    let language = info(doc, "Language:");
    let count = info(doc, "Image Count:");
    Ok(SManga {
        url: path.to_owned(),
        title: Some(title),
        artist: None,
        author: info(doc, "Artist:"),
        language: match language.as_deref() {
            Some("English") => Some("en"),
            Some("Japanese") => Some("ja"),
            Some("Chinese") => Some("zh"),
            Some("Korean") => Some("ko"),
            Some("Spanish") => Some("es"),
            Some("French") => Some("fr"),
            Some("German") => Some("de"),
            Some("Portuguese") => Some("pt"),
            Some("Italian") => Some("it"),
            Some("Russian") => Some("ru"),
            _ => None,
        }
        .map(str::to_owned),
        extra_info: [("Images", &count), ("Language", &language)]
            .into_iter()
            .filter_map(|(label, v)| {
                Some(ext_common::api::ExtraInfo {
                    label: label.to_owned(),
                    value: v.clone()?,
                })
            })
            .collect(),
        description: markdown_fields(&[("Language", language), ("Images", count)]),
        genre: if genre.is_empty() {
            None
        } else {
            Some(genre.join(", "))
        },
        status: 0,
        thumbnail_url: images.first().cloned(),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn markdown_fields(fields: &[(&str, Option<String>)]) -> Option<String> {
    let parts: Vec<String> = fields
        .iter()
        .filter_map(|(label, value)| {
            let trimmed = value
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())?;
            Some(format!("**{label}:** {trimmed}"))
        })
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" \u{b7} "))
    }
}

struct Query {
    pairs: Vec<(String, String)>,
}

impl Query {
    fn new() -> Self {
        Self { pairs: Vec::new() }
    }

    fn add(&mut self, name: &str, value: &str) {
        self.pairs.push((name.to_owned(), value.to_owned()));
    }

    fn build(&self, path: &str) -> String {
        if self.pairs.is_empty() {
            return format!("{BASE_URL}{path}");
        }
        let query = self
            .pairs
            .iter()
            .map(|(name, value)| format!("{name}={}", encode_query_value(value)))
            .collect::<Vec<_>>()
            .join("&");
        format!("{BASE_URL}{path}?{query}")
    }
}

fn encode_query_value(value: &str) -> String {
    let encoded = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("v", value)
        .finish();
    encoded.get(2..).unwrap_or_default().replace('+', "%20")
}

fn select_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn uri_part<'a>(options: &'a [(&'a str, &'a str)], state: usize) -> &'a str {
    options.get(state).map_or("", |(_, value)| *value)
}

#[async_trait]
impl Source for YaoiHavenReborn {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters())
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
        self.get_doujinshi(&Self::list_url(page)).await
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
        let mut url = Query::new();
        if page > 1 {
            url.add("page", &page.to_string());
        }
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            url.add("name", trimmed);
        }
        let language = uri_part(LANGUAGES, select_state(filters, 0));
        if !language.is_empty() {
            url.add("language", language);
        }
        let color = uri_part(COLORS, select_state(filters, 1));
        if !color.is_empty() {
            url.add("color", color);
        }
        let tags = uri_part(TAG_MATCHES, select_state(filters, 2));
        if !tags.is_empty() {
            url.add("tagsearchtype", tags);
        }
        self.get_doujinshi(&url.build("/doujinshi/")).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}{}", manga.url);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_document(&response.text());
        let in_progress = in_progress(&manga.memo);
        let mut details = parse_details(&doc, &base, &manga.url)?;
        details.memo.clone_from(&manga.memo);
        details.status = match in_progress {
            Some(true) => 1,
            Some(false) => 2,
            None => 0,
        };
        details.update_strategy = if in_progress == Some(false) {
            UpdateStrategy::OnlyFetchOnce
        } else {
            UpdateStrategy::AlwaysUpdate
        };
        details.initialized = true;
        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Chapter".to_owned(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_date(info(&doc, "Updated:").as_deref()),
            memo: Map::new(),
            ..Default::default()
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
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
        let doc = self
            .details_page(&format!("{BASE_URL}{}", chapter.url))
            .await?;
        let base = Url::parse(&format!("{BASE_URL}{}", chapter.url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(page_images(&doc, &base)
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

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => return Err(SourceError::Unsupported),
        };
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

fn filters() -> Vec<Filter> {
    let mut filters = vec![
        select_filter("Language", LANGUAGES),
        select_filter("Color", COLORS),
        select_filter("Included tags", TAG_MATCHES),
        Filter::Header {
            name: "Press Reset to load the tags".to_owned(),
        },
        Filter::Separator {
            name: String::new(),
        },
    ];
    filters.push(Filter::Header {
        name: FILTER_HINT.to_owned(),
    });
    filters
}

fn select_filter(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn javascript_escapes_are_unescaped() {
        assert_eq!(unescape_js(r"Daddy\u0027s Boy"), "Daddy's Boy");
        assert_eq!(unescape_js(r"a\'b"), "a'b");
        assert_eq!(unescape_js(r"back\\slash"), r"back\slash");
        assert_eq!(unescape_js(r"line\nbreak"), "linenbreak");
    }

    #[test]
    fn entries_are_read_from_the_script() {
        let script = concat!(
            "doujinshi: [\n",
            "  { name: 'Daddy\\u0027s Boy', slug: 'a-eng', artist: 'Asmodis', ",
            "inProgress: false, coverImage: '/media/cache/x.webp' },\n",
            "],\n pages: 3, page: 1,\n",
        );
        let base = Url::parse("https://yaoihavenreborn.com/doujinshi/").unwrap();
        let page = parse_list(script, &base).unwrap();
        assert_eq!(page.mangas.len(), 1);
        let manga = page.mangas.first().unwrap();
        assert_eq!(manga.url, "/doujinshi/a-eng/");
        assert_eq!(manga.title.as_deref(), Some("Daddy's Boy"));
        assert_eq!(manga.author.as_deref(), Some("Asmodis"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://yaoihavenreborn.com/media/cache/x.webp")
        );
        assert_eq!(manga.memo.get(IN_PROGRESS), Some(&Value::from(false)));
        assert!(page.has_next_page);
    }

    #[test]
    fn dates_use_the_site_zone() {
        assert_eq!(
            parse_date(Some("Nov. 23, 2026, 9:27 p.m.")),
            1_795_410_000_000
        );
        assert_eq!(parse_date(Some("March 3, 2026, noon")), 1_772_514_000_000);
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("today")), 0);
    }

    #[test]
    fn descriptions_join_the_fields_with_dots() {
        assert_eq!(
            markdown_fields(&[
                ("Language", Some("English".to_owned())),
                ("Images", Some("47".to_owned())),
            ])
            .as_deref(),
            Some("**Language:** English \u{b7} **Images:** 47")
        );
        assert_eq!(
            markdown_fields(&[("Language", Some(String::new())), ("Images", None)]),
            None
        );
    }

    #[test]
    fn search_queries_follow_the_original_parameter_order() {
        let mut query = Query::new();
        query.add("page", "2");
        query.add("name", "love");
        query.add("tagsearchtype", "all");
        assert_eq!(
            query.build("/doujinshi/"),
            "https://yaoihavenreborn.com/doujinshi/?page=2&name=love&tagsearchtype=all"
        );
        assert_eq!(
            Query::new().build("/doujinshi/"),
            "https://yaoihavenreborn.com/doujinshi/"
        );
    }
}
