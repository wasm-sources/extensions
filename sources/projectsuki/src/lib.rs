mod api;
mod extract;
mod htmlutil;
mod paths;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::extract::{
    BASE_URL, Book, BookChapter, BookDetail, Extractor, UNKNOWN_LANGUAGE, chapter_number_value,
    image_src,
};
use crate::paths::{chapter_pattern, page_pattern};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 8_965_918_600_406_781_666;
const DESCRIPTION_DIVIDER: &str = "/=/-/=/-/=/-/=/-/=/-/=/-/=/-/=/";

const PREF_SEARCH_MODE: &str = "ps-default-search-mode";
const PREF_WHITELIST: &str = "ps-languages-whitelist";
const PREF_BLACKLIST: &str = "ps-languages-blacklist";

const SEARCH_MODE_SUMMARY: &str = "Select which Search Mode to use by default. Can be useful for global searches. Smart is recommended.\n - Smart: Searches for books that have chapters using Unicode ICU Collation and utilities, should work for queries in all languages.\n - Simple: Ideally the same as Smart. Necessary for Android API < 24. MIGHT make searches faster. Might be unreliable for non-english characters.\n - Full Site: Executes a /search web query on the website. Might return non-relevant results without chapters.";
const WHITELIST_SUMMARY: &str = "NOTE: You will need to refresh comics that have already been fetched!! (drag down in the comic page in tachiyomi)\n\nWhen empty will allow all languages (see blacklisting).\nIt will match the string present in the \"Language\" column of the chapter (NOT case sensitive).\nChapters that do not have a \"Language\" column, will be listed as \"unknown\", which is always whitelisted (see blacklisting).";
const BLACKLIST_SUMMARY: &str = "NOTE: You will need to refresh comics that have already been fetched!! (drag down in the comic page in tachiyomi)\n\nWhen a language is in BOTH whitelist and blacklist, it will be EXCLUDED.\nIt will match the string present in the \"Language\" column of the chapter (NOT case sensitive).\nChapters that do not have a \"Language\" column, will be listed as \"unknown\", you can exclude them by adding \"unknown\" to the list (e.g. \"Chinese, unknown, Alienese\").";
const WHITELIST_DIALOG_TITLE: &str = "Include chapters in the following languages:";
const WHITELIST_DIALOG_MESSAGE: &str = "Enter the languages you want to include by separating them with a comma ',' (e.g. \"English, SPANISH, gReEk\", without quotes (\")).";
const BLACKLIST_DIALOG_TITLE: &str = "Exclude chapters in the following languages:";
const BLACKLIST_DIALOG_MESSAGE: &str = "Enter the languages you want to exclude by separating them with a comma ',' (e.g. \"English, SPANISH, gReEk\", without quotes (\")).";

const SEARCH_MODES: &[(&str, SearchMode)] = &[
    ("Smart", SearchMode::Smart),
    ("Simple", SearchMode::Simple),
    ("Full Site", SearchMode::FullSite),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SearchMode {
    Smart,
    Simple,
    FullSite,
}

impl SearchMode {
    fn index(self) -> i32 {
        match self {
            Self::Smart => 0,
            Self::Simple => 1,
            Self::FullSite => 2,
        }
    }

    fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Simple,
            2 => Self::FullSite,
            _ => Self::Smart,
        }
    }

    fn display(self) -> &'static str {
        match self {
            Self::Smart => "Smart",
            Self::Simple => "Simple",
            Self::FullSite => "Full Site",
        }
    }
}

struct Prefs {
    search_mode: SearchMode,
    whitelist: String,
    blacklist: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            search_mode: SearchMode::Smart,
            whitelist: String::new(),
            blacklist: String::new(),
        }
    }
}

fn split_languages(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty())
        .collect()
}

pub struct Projectsuki {
    info: SourceInfo,
    net: Net,
    now: Clock,
    prefs: Mutex<Prefs>,
}

impl Projectsuki {
    #[must_use]
    pub fn new(_lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Project Suki".to_owned(),
                lang: "all".to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: "Project Suki (ALL)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            prefs: Mutex::new(Prefs::default()),
        }
    }

    fn prefs(&self) -> Result<MutexGuard<'_, Prefs>, SourceError> {
        self.prefs
            .lock()
            .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    fn extractor(&self, document: Html, base: Url) -> Extractor {
        Extractor::new(document, base, (self.now)())
    }

    fn search_manga_parse(
        &self,
        document: Html,
        base: Url,
        override_has_next: Option<bool>,
    ) -> Result<MangasPage, SourceError> {
        let books = self.extractor(document, base).books()?;
        let has_next = override_has_next.unwrap_or(books.len() >= 30);
        mangas_page(books, has_next)
    }

    async fn full_site_search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = format!(
            "{BASE_URL}/search?page={}&q={}",
            page - 1,
            encode_query_value(query)
        );
        let mut adv = false;
        if let Some(origin) = selected_origin(filters) {
            push_adv(&mut url, &mut adv);
            url.push_str("&origin=");
            url.push_str(origin);
        }
        if let Some(status) = selected_status(filters) {
            push_adv(&mut url, &mut adv);
            url.push_str("&status=");
            url.push_str(status);
        }
        if let Some(author) = text_filter(filters, 9) {
            push_adv(&mut url, &mut adv);
            url.push_str("&author=");
            url.push_str(&encode_query_value(&author));
        }
        if let Some(artist) = text_filter(filters, 11) {
            push_adv(&mut url, &mut adv);
            url.push_str("&artist=");
            url.push_str(&encode_query_value(&artist));
        }
        let (document, base) = self.get_document(url).await?;
        self.search_manga_parse(document, base, None)
    }

    fn manga_details(manga: &SManga, extractor: &Extractor) -> Result<SManga, SourceError> {
        let details = extractor.book_details()?;
        let mut out = manga.clone();
        out.title = Some(details.book.raw_title.clone());
        out.thumbnail_url = Some(details.book.thumbnail.to_string());
        out.author = detail_data(&details.details, BookDetail::Author);
        out.artist = detail_data(&details.details, BookDetail::Artist);
        let status_text = detail_data(&details.details, BookDetail::Status)
            .unwrap_or_default()
            .to_lowercase();
        let status = match status_text.as_str() {
            "ongoing" => 1,
            "completed" => 2,
            "hiatus" => 6,
            "cancelled" => 5,
            _ => 0,
        };
        out.status = status;
        out.update_strategy = if matches!(status, 2 | 4 | 5) {
            UpdateStrategy::OnlyFetchOnce
        } else {
            UpdateStrategy::AlwaysUpdate
        };
        out.description = Some(description(&details));
        out.alt_titles = detail_data(&details.details, BookDetail::AltTitle)
            .into_iter()
            .collect();
        out.rating = detail_data(&details.details, BookDetail::UserRating)
            .and_then(|value| value.split('/').next()?.trim().parse::<i32>().ok())
            .and_then(|score| ext_common::metadata::rating_from_scale(f64::from(score), 5.0, None));
        out.stats = ext_common::api::MangaStats {
            views: detail_data(&details.details, BookDetail::Views)
                .as_deref()
                .and_then(parse_count),
            ..Default::default()
        };
        out.extra_info = [
            BookDetail::ReleaseYear,
            BookDetail::Official,
            BookDetail::Purchase,
        ]
        .into_iter()
        .filter_map(|kind| {
            details
                .details
                .iter()
                .find(|(k, _)| *k == kind)
                .map(|(_, processed)| ext_common::api::ExtraInfo {
                    label: processed
                        .label
                        .strip_suffix(':')
                        .unwrap_or(&processed.label)
                        .to_owned(),
                    value: processed.data.clone(),
                })
        })
        .collect();
        out.original_language = detail_data(&details.details, BookDetail::Origin)
            .as_deref()
            .and_then(Extractor::origin_language)
            .map(str::to_owned);
        let genre = detail_data(&details.details, BookDetail::Genre)
            .ok_or_else(|| SourceError::Other("missing genre".to_owned()))?;
        out.genres = genre
            .split(", ")
            .map(str::trim)
            .filter(|g| !g.is_empty())
            .map(str::to_owned)
            .collect();
        out.genre = None;
        out.initialized = true;
        Ok(out)
    }

    fn chapter_list(&self, extractor: &Extractor) -> Result<Vec<SChapter>, SourceError> {
        let groups = extractor.book_chapters()?;
        let (blacklist_raw, whitelist_raw) = {
            let prefs = self.prefs()?;
            (prefs.blacklist.clone(), prefs.whitelist.clone())
        };
        let blacklisted = split_languages(&blacklist_raw);
        let whitelisted = split_languages(&whitelist_raw);

        let mut selected: Vec<BCChapter> = Vec::new();
        for (group, chapters) in groups {
            for chapter in chapters {
                if blacklisted.contains(&chapter.language) {
                    continue;
                }
                if !whitelisted.is_empty()
                    && chapter.language != UNKNOWN_LANGUAGE
                    && !whitelisted.contains(&chapter.language)
                {
                    continue;
                }
                selected.push(BCChapter {
                    group: group.clone(),
                    chapter,
                });
            }
        }
        selected.sort_by(|left, right| {
            right
                .chapter
                .number
                .cmp(&left.chapter.number)
                .then_with(|| left.group.cmp(&right.group))
                .then_with(|| left.chapter.language.cmp(&right.chapter.language))
        });

        selected
            .into_iter()
            .map(|entry| {
                let BCChapter { group, chapter } = entry;
                let number = chapter
                    .number
                    .ok_or_else(|| SourceError::Other("missing chapter number".to_owned()))?;
                let url = raw_relative(&chapter.url).ok_or_else(|| {
                    SourceError::Other("could not relativize chapter url".to_owned())
                })?;
                let number_f64 = if number.sub == 0 {
                    Some(f64::from(number.main))
                } else {
                    format!("{}.{}", number.main, number.sub)
                        .parse::<f64>()
                        .ok()
                };
                Ok(SChapter {
                    url,
                    name: chapter.title,
                    chapter_number: chapter_number_value(number),
                    number: number_f64.map(ext_common::metadata::chapter_number_string),
                    scanlators: vec![format!("{group} | {}", capitalize(&chapter.language))],
                    scanlator: None,
                    date_upload: chapter.date_added,
                    memo: serde_json::Map::new(),
                    ..Default::default()
                })
            })
            .collect()
    }

    async fn fetch_pages(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Url::parse(&format!("{BASE_URL}{}", chapter.url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let matched = chapter_pattern().matches(&url);
        if !matched.does_match() {
            return Err(SourceError::Other(format!(
                "chapter url {} does not match expected pattern",
                chapter.url
            )));
        }
        let book_id = matched
            .group(1, 1)
            .ok_or_else(|| SourceError::Other("missing book id".to_owned()))?;
        let chapter_id = matched
            .group(2, 1)
            .ok_or_else(|| SourceError::Other("missing chapter id".to_owned()))?;
        let body = format!(r#"{{"bookid":"{book_id}","chapterid":"{chapter_id}","first":"true"}}"#);
        let response = self
            .net
            .send(
                Request::post(format!("{BASE_URL}/callpage"), body.into_bytes())
                    .header("Content-Type", "application/json")
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?
            .success()?;
        let parsed: PagesResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let fragment = Html::parse_fragment(&parsed.src);
        let base = Url::parse(&format!("{BASE_URL}/"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut urls: Vec<(String, u32)> = Vec::new();
        for element in fragment
            .root_element()
            .descendants()
            .filter_map(ElementRef::wrap)
        {
            let Some(src) = image_src(&base, element) else {
                continue;
            };
            let matched = page_pattern().matches(&src);
            if !matched.does_match() {
                continue;
            }
            let Some(number) = matched
                .group(4, 1)
                .and_then(|value| value.parse::<u32>().ok())
            else {
                continue;
            };
            let key = src.to_string();
            if !urls.iter().any(|(existing, _)| existing == &key) {
                urls.push((key, number));
            }
        }
        if urls.is_empty() {
            return Err(SourceError::Other(
                "chapter pages URLs aren't in the expected format!".to_owned(),
            ));
        }
        urls.sort_by_key(|(_, number)| *number);
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, (image_url, _))| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
    }
}

struct BCChapter {
    group: String,
    chapter: BookChapter,
}

#[derive(serde::Deserialize)]
struct PagesResponse {
    src: String,
}

fn mangas_page(books: Vec<Book>, has_next_page: bool) -> Result<MangasPage, SourceError> {
    let mangas = books
        .into_iter()
        .map(|book| {
            let Book {
                thumbnail,
                raw_title,
                url,
            } = book;
            Ok(SManga {
                url: raw_relative(&url).ok_or_else(|| {
                    SourceError::Other("could not relativize book url".to_owned())
                })?,
                title: Some(raw_title),
                artist: None,
                author: None,
                description: None,
                genre: None,
                status: 0,
                thumbnail_url: Some(thumbnail.to_string()),
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: serde_json::Map::new(),
                ..Default::default()
            })
        })
        .collect::<Result<Vec<_>, SourceError>>()?;
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn raw_relative(url: &Url) -> Option<String> {
    let raw = url.as_str();
    let relative = raw.strip_prefix(BASE_URL)?;
    if relative.starts_with('/') {
        Some(relative.to_owned())
    } else if relative.is_empty() {
        Some("/".to_owned())
    } else {
        Some(format!("/{relative}"))
    }
}

fn parse_count(text: &str) -> Option<i64> {
    let cleaned = text.trim().replace(',', "");
    if cleaned.is_empty() {
        return None;
    }
    let (num_part, multiplier) = match cleaned.chars().last()? {
        'k' | 'K' => (&cleaned[..cleaned.len() - 1], 1_000.0),
        'm' | 'M' => (&cleaned[..cleaned.len() - 1], 1_000_000.0),
        'b' | 'B' => (&cleaned[..cleaned.len() - 1], 1_000_000_000.0),
        _ => (cleaned.as_str(), 1.0),
    };
    let parsed = num_part.trim().parse::<f64>().ok()?;
    if !parsed.is_finite() {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "view counts fit in i64"
    )]
    Some((parsed * multiplier).round() as i64)
}

fn detail_data(details: &[(BookDetail, extract::Processed)], detail: BookDetail) -> Option<String> {
    details
        .iter()
        .find(|(kind, _)| *kind == detail)
        .map(|(_, processed)| processed.data.clone())
}

fn description(details: &extract::BookDetails) -> String {
    let mut out = String::new();
    if !details.alerts.is_empty() {
        out.push_str(
            "Alerts have been found, refreshing the book/manga later might help in removing them.\n\n",
        );
        for alert in &details.alerts {
            out.push_str(alert);
            out.push('\n');
        }
        out.push_str(DESCRIPTION_DIVIDER);
        out.push_str("\n\n\n");
    }
    out.push_str(&details.description);
    out.push_str("\n\n");
    out.push_str(DESCRIPTION_DIVIDER);
    out.push_str("\n\n");
    for detail in [BookDetail::Status, BookDetail::Origin] {
        if let Some((_, processed)) = details.details.iter().find(|(kind, _)| *kind == detail) {
            out.push_str(&processed.label);
            out.push_str("  ");
            out.push_str(processed.data.trim());
            out.push('\n');
        }
    }
    out
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + chars.as_str()
    })
}

fn select_state(filters: &[FilterChange], position: i32) -> Option<usize> {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

fn text_filter(filters: &[FilterChange], position: i32) -> Option<String> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.clone())
        .filter(|value| !value.trim().is_empty())
}

fn selected_origin(filters: &[FilterChange]) -> Option<&'static str> {
    const ORIGINS: &[&str] = &["", "kr", "cn", "jp"];
    ORIGINS
        .get(select_state(filters, 5).unwrap_or(0))
        .copied()
        .filter(|value| !value.is_empty())
}

fn selected_status(filters: &[FilterChange]) -> Option<&'static str> {
    const STATUSES: &[&str] = &["", "ongoing", "completed", "hiatus", "cancelled"];
    STATUSES
        .get(select_state(filters, 6).unwrap_or(0))
        .copied()
        .filter(|value| !value.is_empty())
}

fn push_adv(url: &mut String, adv: &mut bool) {
    if !*adv {
        url.push_str("&adv=1");
        *adv = true;
    }
}

fn encode_query_value(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'.'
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
            )
        {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[async_trait]
impl Source for Projectsuki {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mode = self.prefs()?.search_mode;
        Ok(vec![
            Filter::Header {
                name: "See Extensions > Project Suki > Gear icon".to_owned(),
            },
            Filter::Header {
                name: "for differences and for how to set the default.".to_owned(),
            },
            Filter::Select {
                name: "Search Mode".to_owned(),
                values: SEARCH_MODES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: mode.index(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "All filters below will only work in Full Site mode.".to_owned(),
            },
            Filter::Select {
                name: "Origin".to_owned(),
                values: ["Any", "Korea", "China", "Japan"]
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: ["Any", "Ongoing", "Completed", "Hiatus", "Cancelled"]
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Search by a single author:".to_owned(),
            },
            Filter::Text {
                name: "Author".to_owned(),
                default: String::new(),
            },
            Filter::Header {
                name: "Search by a single artist:".to_owned(),
            },
            Filter::Text {
                name: "Artist".to_owned(),
                default: String::new(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let prefs = self.prefs()?;
        Ok(vec![
            Preference::ListPreference {
                key: Some(PREF_SEARCH_MODE.to_owned()),
                title: Some("Default search mode".to_owned()),
                summary: Some(SEARCH_MODE_SUMMARY.to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(prefs.search_mode.display().to_owned()),
                default: Some("Smart".to_owned()),
                entries: SEARCH_MODES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                entry_values: SEARCH_MODES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
            },
            Preference::EditTextPreference {
                key: Some(PREF_WHITELIST.to_owned()),
                title: Some("Whitelisted languages".to_owned()),
                summary: Some(WHITELIST_SUMMARY.to_owned()),
                visible: true,
                enabled: true,
                current_value: None,
                default: None,
                dialog_title: Some(WHITELIST_DIALOG_TITLE.to_owned()),
                dialog_message: Some(WHITELIST_DIALOG_MESSAGE.to_owned()),
                text: None,
            },
            Preference::EditTextPreference {
                key: Some(PREF_BLACKLIST.to_owned()),
                title: Some("Blacklisted languages".to_owned()),
                summary: Some(BLACKLIST_SUMMARY.to_owned()),
                visible: true,
                enabled: true,
                current_value: None,
                default: None,
                dialog_title: Some(BLACKLIST_DIALOG_TITLE.to_owned()),
                dialog_message: Some(BLACKLIST_DIALOG_MESSAGE.to_owned()),
                text: None,
            },
        ])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let PrefValue::Text(text) = value {
            let mut prefs = self.prefs()?;
            match position {
                0 => {
                    prefs.search_mode = SEARCH_MODES
                        .iter()
                        .find(|(label, _)| *label == text)
                        .map_or(SearchMode::Smart, |(_, mode)| *mode);
                }
                1 => prefs.whitelist = text,
                2 => prefs.blacklist = text,
                _ => {}
            }
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (document, base) = self
            .get_document(format!("{BASE_URL}/browse/{}", page - 1))
            .await?;
        self.search_manga_parse(document, base, None)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(format!("{BASE_URL}/")).await?;
        self.search_manga_parse(document, base, Some(false))
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let default_mode = self.prefs()?.search_mode;
        let mode = select_state(filters, 2).map_or(default_mode, SearchMode::from_index);
        match mode {
            SearchMode::Smart => {
                let _ = api::fetch_book_search(&self.net).await?;
                Err(SourceError::Other(
                    "Unexpected RuntimeException: Stub! @filteredBooks".to_owned(),
                ))
            }
            SearchMode::Simple => {
                let books = api::fetch_book_search(&self.net).await?;
                mangas_page(api::simple_search_mangas_page(&books, query), false)
            }
            SearchMode::FullSite => self.full_site_search(page, query, filters).await,
        }
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self
            .get_document(format!("{BASE_URL}{}", manga.url))
            .await?;
        let extractor = self.extractor(document, base);
        let details = Self::manga_details(&manga, &extractor)?;
        let chapters = self.chapter_list(&extractor)?;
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.fetch_pages(chapter).await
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
    fn builds_relative_book_urls() {
        let url = Url::parse("https://projectsuki.com/book/200170").unwrap();
        assert_eq!(raw_relative(&url).as_deref(), Some("/book/200170"));
        let other = Url::parse("https://example.com/book/1").unwrap();
        assert_eq!(raw_relative(&other), None);
    }

    #[test]
    fn reads_search_modes_and_copies_query_values() {
        assert_eq!(SearchMode::from_index(0), SearchMode::Smart);
        assert_eq!(SearchMode::from_index(2), SearchMode::FullSite);
        assert_eq!(encode_query_value("a b&c"), "a%20b%26c");
        assert_eq!(encode_query_value("hero"), "hero");
    }

    #[test]
    fn title_cases_language_names() {
        assert_eq!(capitalize("english"), "English");
        assert_eq!(capitalize("unknown"), "Unknown");
        assert_eq!(capitalize(""), "");
    }

    #[test]
    fn reads_chapter_numbers_from_titles() {
        assert_eq!(
            crate::extract::analyze_chapter_number("Chapter 36"),
            Some(crate::extract::ChapterNumber { main: 36, sub: 0 })
        );
    }
}
