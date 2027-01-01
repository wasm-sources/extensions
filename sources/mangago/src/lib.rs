#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, TriState, UpdateStrategy,
};
use ext_common::{Net, Request};
use md5::{Digest, Md5};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.mangago.me";
const SOURCE_ID: i64 = 2_470_059_397_662_084_186;
const PREF_REMOVE_RAW: &str = "pref_remove_raw";
const PREF_REMOVE_TITLE_VERSION: &str = "REMOVE_TITLE_VERSION";
const PREF_SCANLATOR_BLACKLIST: &str = "pref_scanlator_blacklist";
const CHAPTER_JS_ERROR: &str = "java.security.NoSuchAlgorithmException: Cannot find any provider supporting AES/CBC/ZEROBYTEPADDING";

static TITLE_VERSION: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"^(?:\s*(?:\([^()]*\)|\{[^{}]*\}|\[[^]]*\]|«[^»]*»|〘[^〙]*〙|「[^」]*」|『[^』]*』|≪[^≫]*≫|﹛[^﹜]*﹜|〖[^〖〗]*〗|𖤍.+?𖤍|《[^》]*》|⌜.+?⌝|⟨[^⟩]*⟩)\s*)+|(?:\s*(?:\([^()]*\)|\{[^{}]*\}|\[[^]]*\]|«[^»]*»|〘[^〙]*〙|「[^」]*」|『[^』]*』|≪[^≫]*≫|﹛[^﹜]*﹜|〖[^〖〗]*〗|𖤍.+?𖤍|《[^》]*》|⌜.+?⌝|⟨[^⟩]*⟩|/\s*Official)\s*)+$",
    )
    .ok()
});
static RELEASED: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"([0-9]{4}) released").ok());

struct Prefs {
    remove_raw: bool,
    remove_title_version: bool,
    scanlator_blacklist: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            remove_raw: true,
            remove_title_version: false,
            scanlator_blacklist: String::new(),
        }
    }
}

impl Prefs {
    fn blacklist(&self) -> Vec<String> {
        self.scanlator_blacklist
            .split([',', '\n'])
            .map(|name| name.trim().to_lowercase())
            .filter(|name| !name.is_empty())
            .collect()
    }
}

pub struct Mangago {
    info: SourceInfo,
    net: Net,
    prefs: Mutex<Prefs>,
}

impl Mangago {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Mangago".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Mangago ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            prefs: Mutex::new(Prefs::default()),
        }
    }

    fn fetch_request(url: &str) -> Request {
        Request::get(url).header("Cookie", "_m_superu=1")
    }

    async fn fetch_doc(&self, url: &str) -> Result<(Html, String), SourceError> {
        let response = self.net.send(Self::fetch_request(url)).await?.success()?;
        Ok((Html::parse_document(&response.text()), response.url))
    }

    fn parse_mangas_page(doc: &Html, base: &str) -> Result<MangasPage, SourceError> {
        let items = selector(".updatesli, .pic_list > li")?;
        let mangas = doc
            .select(&items)
            .filter_map(|element| manga_from_element(element, base))
            .collect();
        let next = selector(".current+li > a")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next).next().is_some(),
        })
    }

    fn parse_details(&self, doc: &Html, base: &str) -> Result<SManga, SourceError> {
        let remove_version = self
            .prefs
            .lock()
            .is_ok_and(|prefs| prefs.remove_title_version);
        let mut manga = empty_manga();
        if let Some(title) = doc.select(&selector(".w-title h1")?).next().map(jsoup_text) {
            manga.title = Some(if remove_version {
                TITLE_VERSION.as_ref().map_or_else(
                    || title.clone(),
                    |regex| regex.replace_all(&title, "").into_owned(),
                )
            } else {
                title
            });
        }

        let Some(info) = doc.select(&selector("#information")?).next() else {
            return Ok(manga);
        };
        manga.thumbnail_url = info
            .select(&selector("img")?)
            .next()
            .and_then(|image| abs_url(base, image, "src"));
        let summary = info
            .select(&selector(".manga_summary")?)
            .next()
            .map(jsoup_text)
            .filter(|text| !text.eq_ignore_ascii_case("not found..."));
        let rating = info
            .select(&selector("#interest_sectl .rating_num")?)
            .next()
            .map(jsoup_text)
            .and_then(|text| text.trim().parse::<f64>().ok());
        let votes = info
            .select(&selector(
                "#interest_sectl a[href*=\"/home/manga/status/\"]",
            )?)
            .next()
            .map(jsoup_text)
            .and_then(|text| {
                text.split(' ')
                    .next()
                    .and_then(|count| count.parse::<i64>().ok())
            });
        let (released, alt_names) = Self::apply_info_rows(&mut manga, info)?;
        let mut description = MarkdownDescription::default();
        description.rating(rating, votes);
        description.field("Released", released.as_deref());
        description.description(summary.as_deref());
        description.alt_titles(&alt_names);
        manga.alt_titles = alt_names;
        manga.genres = manga.effective_genres();
        manga.rating = rating.and_then(|v| {
            ext_common::metadata::rating_from_scale(
                v,
                10.0,
                votes.and_then(|n| i32::try_from(n).ok()),
            )
        });
        manga.extra_info = [("Released", released)]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|s| !s.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.into(),
                        value,
                    })
            })
            .collect();
        manga.description = description.build();
        Ok(manga)
    }

    fn apply_info_rows(
        manga: &mut SManga,
        info: ElementRef<'_>,
    ) -> Result<(Option<String>, Vec<String>), SourceError> {
        let rows = selector(".manga_info li, .manga_right tr")?;
        let labels = selector("b, label")?;
        let links = selector("a")?;
        let spans = selector("span")?;
        let mut released: Option<String> = None;
        let mut alt_names: Vec<String> = Vec::new();
        for element in info.select(&rows) {
            let label = element
                .select(&labels)
                .next()
                .map_or_else(String::new, jsoup_text);
            match label.to_lowercase().as_str() {
                "alternative:" => {
                    let raw = jsoup_text(element);
                    let raw = raw.trim_start_matches(&label);
                    let parts: Vec<&str> = if raw.contains('/') || raw.contains(';') {
                        raw.split(['/', ';']).collect()
                    } else {
                        raw.split(',').collect()
                    };
                    alt_names = parts
                        .into_iter()
                        .filter(|part| !part.trim().eq_ignore_ascii_case("none"))
                        .map(|part| part.trim().to_owned())
                        .collect();
                }
                "status:" => {
                    manga.status = match element.select(&spans).next().map(jsoup_text).as_deref() {
                        Some(text) if text.eq_ignore_ascii_case("ongoing") => 1,
                        Some(text) if text.eq_ignore_ascii_case("completed") => 2,
                        _ => 0,
                    };
                }
                "author(s):" | "author:" => {
                    manga.author = Some(
                        element
                            .select(&links)
                            .map(jsoup_text)
                            .collect::<Vec<_>>()
                            .join(", "),
                    );
                    let text = jsoup_text(element);
                    released = RELEASED
                        .as_ref()
                        .and_then(|regex| regex.captures(&text))
                        .and_then(|captures| {
                            captures.get(1).map(|found| found.as_str().to_owned())
                        });
                }
                "genre(s):" => {
                    manga.genre = Some(
                        element
                            .select(&links)
                            .map(jsoup_text)
                            .collect::<Vec<_>>()
                            .join(", "),
                    );
                }
                _ => {}
            }
        }
        Ok((released, alt_names))
    }

    fn parse_chapters(&self, doc: &Html, base: &str) -> Result<Vec<SChapter>, SourceError> {
        let (remove_raws, blacklist) = {
            let prefs = self
                .prefs
                .lock()
                .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
            (prefs.remove_raw, prefs.blacklist())
        };
        let rows = selector(
            ":is(table#raws_table, table#chapter_table) > tbody > tr, table.uk-table > tbody > tr",
        )?;
        let link_selector = selector("a.chico")?;
        let scanlator_selector = selector("td.no a, td.uk-table-shrink a")?;
        let date_selector = selector("td:last-child")?;
        let mut chapters = Vec::new();
        for element in doc.select(&rows) {
            let Some(link) = element.select(&link_selector).next() else {
                continue;
            };
            let href = link.attr("href").unwrap_or_default();
            if href.contains("/raw/") && remove_raws {
                continue;
            }
            let name = jsoup_text(link);
            if name.is_empty() {
                continue;
            }
            let date = element
                .select(&date_selector)
                .next()
                .map(jsoup_text)
                .map_or(0, |text| parse_date(&text));
            let scanlator = element
                .select(&scanlator_selector)
                .next()
                .map(jsoup_text)
                .filter(|text| !text.is_empty());
            if let Some(scanlator) = &scanlator
                && blacklist.contains(&scanlator.to_lowercase())
            {
                continue;
            }
            let chapter_url = abs_url(base, link, "href");
            let mut memo = Map::new();
            if let Some(chapter_url) = chapter_url {
                memo.insert("chapterUrl".to_owned(), Value::from(chapter_url));
            }
            chapters.push(SChapter {
                url: stable_chapter_id(date, &name, scanlator.as_deref()),
                name,
                chapter_number: -1.0,
                scanlators: vec![scanlator.clone().unwrap_or_else(|| "Unknown".to_owned())],
                scanlator: Some(scanlator.unwrap_or_else(|| "Unknown".to_owned())),
                date_upload: date,
                memo,
                ..Default::default()
            });
        }
        Ok(chapters)
    }
}

fn chapter_script_url(doc: &Html, base: &str) -> Option<String> {
    let script = doc
        .select(&selector("script[src*=\"chapter.js\"]").ok()?)
        .next()?;
    let src = script.attr("src")?;
    Some(join(base, src))
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn empty_manga() -> SManga {
    SManga {
        url: String::new(),
        title: None,
        thumbnail_url: None,
        author: None,
        artist: None,
        description: None,
        genre: None,
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn join(base: &str, value: &str) -> String {
    Url::parse(base)
        .ok()
        .and_then(|base| base.join(value.trim()).ok())
        .map_or_else(|| value.to_owned(), |joined| joined.to_string())
}

fn abs_url(base: &str, element: ElementRef<'_>, attr: &str) -> Option<String> {
    let value = element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    Some(join(base, value))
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
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn manga_from_element(element: ElementRef<'_>, base: &str) -> Option<SManga> {
    let link = element.select(&selector(".thm-effect").ok()?).next()?;
    let title = link
        .attr("title")
        .map(str::trim)
        .filter(|text| !text.is_empty())?;
    let href = abs_url(base, link, "href")?;
    let images = selector("img").ok()?;
    let thumbnail_url = link.select(&images).next().and_then(|image| {
        let attr = if image.attr("data-src").is_some() {
            "data-src"
        } else {
            "src"
        };
        abs_url(base, image, attr)
    });
    Some(SManga {
        url: strip_domain(&href),
        title: Some(title.to_owned()),
        thumbnail_url,
        ..empty_manga()
    })
}

fn stable_chapter_id(date: i64, name: &str, scanlator: Option<&str>) -> String {
    let mut digest = Md5::new();
    digest.update(format!("{date}:{name}:{}", scanlator.unwrap_or_default()));
    let mut hex = String::with_capacity(32);
    for byte in digest.finalize() {
        let _formatted = std::fmt::Write::write_fmt(&mut hex, format_args!("{byte:02x}"));
    }
    hex.chars()
        .rev()
        .take(10)
        .collect::<Vec<_>>()
        .iter()
        .rev()
        .collect()
}

const MONTHS: &[&str] = &[
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

fn parse_date(raw: &str) -> i64 {
    let mut parts = raw.split_whitespace();
    let (Some(month), Some(day), Some(year)) = (parts.next(), parts.next(), parts.next()) else {
        return 0;
    };
    let month_name = month.to_lowercase();
    let Some(month) = MONTHS.iter().position(|name| *name == month_name) else {
        return 0;
    };
    let Ok(day) = day.trim_end_matches(',').parse::<u32>() else {
        return 0;
    };
    let Ok(year) = year.parse::<i32>() else {
        return 0;
    };
    let Ok(month) = u32::try_from(month + 1) else {
        return 0;
    };
    chrono::NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map_or(0, |date| date.and_utc().timestamp_millis())
}

const SORT_VALUES: &[(&str, &str)] = &[
    ("Default", "random"),
    ("Views", "view"),
    ("Popular", "comment_count"),
    ("New Manga", "create_date"),
    ("Latest Update", "update_date"),
];

struct SearchState {
    sort: usize,
    statuses: [bool; 2],
    genres: Vec<(String, TriState)>,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            sort: 1,
            statuses: [true, true],
            genres: Vec::new(),
        }
    }
}

impl SearchState {
    fn apply(&mut self, change: &FilterChange) {
        let Ok(position) = usize::try_from(change.position) else {
            return;
        };
        match position {
            1 => {
                if let Some(index) = change
                    .select_state
                    .and_then(|state| usize::try_from(state).ok())
                    && index < SORT_VALUES.len()
                {
                    self.sort = index;
                }
            }
            2 => {
                let Some(child) = change.group_change.as_deref() else {
                    return;
                };
                let Ok(child_position) = usize::try_from(child.position) else {
                    return;
                };
                if let Some(value) = child.check_box_state
                    && let Some(slot) = self.statuses.get_mut(child_position)
                {
                    *slot = value;
                }
            }
            3 => {
                let Some(child) = change.group_change.as_deref() else {
                    return;
                };
                let Ok(child_position) = usize::try_from(child.position) else {
                    return;
                };
                if let Some((_, slot)) = self.genres.get_mut(child_position)
                    && let Some(state) = child.tri_state
                {
                    *slot = state;
                }
            }
            _ => {}
        }
    }

    fn query_params(&self) -> Vec<(String, String)> {
        let mut params = Vec::new();
        let sort = SORT_VALUES
            .get(self.sort)
            .map_or("random", |(_, value)| *value);
        params.push(("sortby".to_owned(), sort.to_owned()));
        for (index, value) in self.statuses.iter().enumerate() {
            let name = if index == 0 { "f" } else { "o" };
            params.push((name.to_owned(), u8::from(*value).to_string()));
        }
        params
    }

    fn included_genres(&self) -> Vec<String> {
        self.genres
            .iter()
            .filter(|(_, state)| *state == TriState::Include)
            .map(|(name, _)| name.clone())
            .collect()
    }

    fn excluded_genres(&self) -> Vec<String> {
        self.genres
            .iter()
            .filter(|(_, state)| *state == TriState::Exclude)
            .map(|(name, _)| name.clone())
            .collect()
    }
}

fn append_param(url: &mut String, first: &mut bool, name: &str, value: &str) {
    url.push(if *first { '?' } else { '&' });
    *first = false;
    url.push_str(name);
    url.push('=');
    url.push_str(value);
}

fn catalog_url(page: i32, state: &SearchState) -> String {
    let included = state.included_genres();
    let path = if included.is_empty() {
        "all".to_owned()
    } else {
        included.join(",")
    };
    let mut url = format!("{BASE_URL}/genre/{path}/{page}");
    let mut first = true;
    for (name, value) in state.query_params() {
        append_param(&mut url, &mut first, &name, &value);
    }
    append_param(
        &mut url,
        &mut first,
        "e",
        &state.excluded_genres().join(","),
    );
    url
}

#[async_trait]
impl Source for Mangago {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Ignored if using text search".to_owned(),
            },
            Filter::Select {
                name: "Sort".to_owned(),
                values: SORT_VALUES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 1,
            },
            Filter::Group {
                name: "Status".to_owned(),
                filters: vec![
                    Filter::CheckBox {
                        name: "Completed".to_owned(),
                        default: true,
                    },
                    Filter::CheckBox {
                        name: "Ongoing".to_owned(),
                        default: true,
                    },
                ],
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let prefs = self
            .prefs
            .lock()
            .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
        Ok(vec![
            Preference::SwitchPreference {
                key: Some(PREF_REMOVE_RAW.to_owned()),
                title: Some("Hide RAW chapters".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: Some(prefs.remove_raw),
                default: true,
            },
            Preference::SwitchPreference {
                key: Some(PREF_REMOVE_TITLE_VERSION.to_owned()),
                title: Some("Remove version information from entry titles".to_owned()),
                summary: Some(
                    "This removes version tags like '(Official)' or '(Yaoi)' from entry titles and helps identify duplicate entries in your library. To update existing entries, enable 'update library manga title' in advanced settings of app"
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(prefs.remove_title_version),
                default: false,
            },
            Preference::EditTextPreference {
                key: Some(PREF_SCANLATOR_BLACKLIST.to_owned()),
                title: Some("Scanlator Blacklist".to_owned()),
                summary: Some(
                    "Filter out chapters from specific scanlators. Comma-separated list of group names."
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(prefs.scanlator_blacklist.clone()),
                default: Some(String::new()),
                dialog_title: Some("Exclude scanlators".to_owned()),
                dialog_message: None,
                text: None,
            },
        ])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        {
            let mut prefs = self
                .prefs
                .lock()
                .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
            match (position, value) {
                (0, PrefValue::Bool(value)) => prefs.remove_raw = value,
                (1, PrefValue::Bool(value)) => prefs.remove_title_version = value,
                (2, PrefValue::Text(value)) => prefs.scanlator_blacklist = value,
                _ => {}
            }
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/genre/all/{page}/?f=1&o=1&sortby=view&e=");
        let (doc, response_url) = self.fetch_doc(&url).await?;
        Self::parse_mangas_page(&doc, &response_url)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/list/latest/all/{page}/");
        let (doc, response_url) = self.fetch_doc(&url).await?;
        Self::parse_mangas_page(&doc, &response_url)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = if query.trim().is_empty() {
            let mut state = SearchState::default();
            for change in filters {
                state.apply(change);
            }
            catalog_url(page, &state)
        } else {
            let mut url = format!("{BASE_URL}/r/l_search");
            let mut first = true;
            append_param(&mut url, &mut first, "name", query);
            append_param(&mut url, &mut first, "page", &page.to_string());
            url
        };
        let (doc, response_url) = self.fetch_doc(&url).await?;
        Self::parse_mangas_page(&doc, &response_url)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}{}", manga.url);
        let (doc, response_url) = self.fetch_doc(&url).await?;
        let mut details = self.parse_details(&doc, &response_url)?;
        details.initialized = true;
        let chapters = self.parse_chapters(&doc, &response_url)?;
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
                .map(|chapter| {
                    chapter
                        .memo
                        .get("chapterUrl")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let reader_url = chapter
            .memo
            .get("chapterUrl")
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("Refresh chapter list".to_owned()))?;
        let chapter_js = {
            let (doc, response_url) = self.fetch_doc(reader_url).await?;
            chapter_script_url(&doc, &response_url)
        };
        if let Some(chapter_js) = chapter_js {
            let _ = self.net.send(Request::get(chapter_js)).await?;
        }
        Err(SourceError::Other(CHAPTER_JS_ERROR.to_owned()))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let parsed =
            Url::parse(&page.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let mut batch_url = parsed.clone();
        batch_url.set_fragment(None);
        let chapter_js = {
            let (doc, response_url) = self.fetch_doc(batch_url.as_str()).await?;
            chapter_script_url(&doc, &response_url)
        };
        if let Some(chapter_js) = chapter_js {
            let _ = self.net.send(Request::get(chapter_js)).await?;
        }
        Err(SourceError::Other(CHAPTER_JS_ERROR.to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.split('#').next().unwrap_or(url).to_owned(),
            _ => self.image_url(page).await?,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_ids_are_the_tail_of_the_hash() {
        assert_eq!(
            stable_chapter_id(0, "sample title", Some("group")),
            "57309d5e7a"
        );
        assert_eq!(stable_chapter_id(0, "name", None), "ff8392e987");
    }

    #[test]
    fn dates_are_midnight_utc() {
        assert_eq!(parse_date("Feb 3, 2021"), 1_612_310_400_000);
        assert_eq!(parse_date("Dec 31, 2024"), 1_735_603_200_000);
        assert_eq!(parse_date("nope"), 0);
    }

    #[test]
    fn catalog_urls_match_the_site_order() {
        let state = SearchState::default();
        assert_eq!(
            catalog_url(1, &state),
            "https://www.mangago.me/genre/all/1?sortby=view&f=1&o=1&e="
        );
        assert_eq!(
            catalog_url(2, &state),
            "https://www.mangago.me/genre/all/2?sortby=view&f=1&o=1&e="
        );
    }

    #[test]
    fn text_search_urls_are_simple() {
        let mut url = format!("{BASE_URL}/r/l_search");
        let mut first = true;
        append_param(&mut url, &mut first, "name", "love");
        append_param(&mut url, &mut first, "page", "1");
        assert_eq!(url, "https://www.mangago.me/r/l_search?name=love&page=1");
    }
}
