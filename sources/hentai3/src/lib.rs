use std::sync::LazyLock;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;

mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://3hentai.net";
const PREF_FULL_TITLE: &str = "full_title";
const PREF_DEFAULT_SORT: &str = "default_popular_sort";
const DEFAULT_SORT: &str = "popular-7d";
const ID_PREFIX: &str = "id:";
const POPULAR_SELECTOR: &str = "a[href*=\"/d/\"]";
const NEXT_PAGE_SELECTOR: &str = "a[rel=next]";

static SHORT_TITLE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\[(?:[^\[\]]|\[[^\[\]]*\])*\]|[({][^)}]*[)}])").ok());
static BRACKETS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\([^)]*\)").ok());
static META_CHARSET: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"(?i)charset\s*=\s*["']?([a-z0-9_-]+)"#).ok());

const POPULAR_SORTS: &[(&str, &str)] = &[
    ("Popular: All Time", "popular"),
    ("Popular: Month", "popular-30d"),
    ("Popular: Week", "popular-7d"),
    ("Popular: Today", "popular-24h"),
];

const SORTS: &[(&str, &str)] = &[
    ("Recent", ""),
    ("Popular: All Time", "popular"),
    ("Popular: Month", "popular-30d"),
    ("Popular: Week", "popular-7d"),
    ("Popular: Today", "popular-24h"),
];

const SOURCES: &[(&str, i64)] = &[
    ("all", 6_915_411_826_598_362_561),
    ("ar", 1_533_969_146_563_051_444),
    ("bg", 2_158_865_776_377_405_902),
    ("ceb", 8_630_005_846_383_434_774),
    ("cs", 3_862_668_659_803_323_645),
    ("de", 7_057_309_244_033_446_342),
    ("en", 7_819_216_870_104_067_677),
    ("es", 373_755_159_908_438_683),
    ("fr", 4_290_439_286_788_644_779),
    ("hu", 8_643_172_240_389_130_297),
    ("id", 49_558_592_523_574_241),
    ("is", 8_884_989_104_958_593_922),
    ("it", 419_728_421_305_339_582),
    ("ja", 2_859_097_949_969_075_077),
    ("jv", 7_615_826_761_003_926_053),
    ("ko", 1_633_661_983_859_923_604),
    ("la", 5_003_216_810_967_182_175),
    ("my", 3_523_364_768_003_208_635),
    ("nl", 7_640_863_230_103_182_507),
    ("pl", 7_940_950_215_101_782_907),
    ("pt", 1_132_983_959_765_816_866),
    ("ru", 4_917_651_850_397_277_037),
    ("th", 3_039_466_073_711_396_152),
    ("tl", 3_940_534_831_604_021_485),
    ("tr", 359_674_482_170_560_410),
    ("uk", 3_501_213_105_339_612_791),
    ("vi", 6_096_870_058_125_388_335),
    ("zh", 6_260_479_722_543_828_095),
];

const LANGUAGES: &[(&str, &str, &str)] = &[
    ("all", "", ""),
    ("en", "english", "eng"),
    ("ja", "japanese", "jpn"),
    ("ko", "korean", "kor"),
    ("zh", "chinese", "zho"),
    ("es", "spanish", "spa"),
    ("pt", "portuguese", "por"),
    ("id", "indonesian", "ind"),
    ("jv", "javanese", "jav"),
    ("tl", "tagalog", "tgl"),
    ("vi", "vietnamese", "vie"),
    ("th", "thai", "tha"),
    ("my", "burmese", "mya"),
    ("tr", "turkish", "tur"),
    ("ru", "russian", "rus"),
    ("uk", "ukrainian", "ukr"),
    ("pl", "polish", "pol"),
    ("de", "german", "deu"),
    ("it", "italian", "ita"),
    ("fr", "french", "fra"),
    ("nl", "dutch", "nld"),
    ("cs", "czech", "ces"),
    ("hu", "hungarian", "hun"),
    ("bg", "bulgarian", "bul"),
    ("is", "icelandic", "isl"),
    ("la", "latin", "lat"),
    ("ar", "arabic", "ara"),
    ("ceb", "cebuano", "ceb"),
];

struct TextInput {
    position: i32,
    kind: &'static str,
    specific: &'static str,
    state: String,
}

struct SearchState {
    sort: usize,
    offset: String,
    favorite: bool,
    texts: Vec<TextInput>,
}

const TEXT_FILTERS: &[(&str, &str)] = &[
    ("tag", ""),
    ("tag", "male"),
    ("tag", "female"),
    ("series", ""),
    ("character", ""),
    ("artist", ""),
    ("group", ""),
    ("language", ""),
    ("category", ""),
    ("added", ""),
    ("pages", ""),
];

pub struct Hentai3 {
    info: SourceInfo,
    net: Net,
    search_lang: &'static str,
    full_title: Mutex<bool>,
    default_sort: Mutex<String>,
}

impl Hentai3 {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let search = LANGUAGES
            .iter()
            .find(|(code, _, _)| *code == lang)
            .map_or("", |(_, search, _)| *search);
        Self {
            info: SourceInfo {
                id: source_id(lang),
                name: "3Hentai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("3Hentai ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            search_lang: search,
            full_title: Mutex::new(false),
            default_sort: Mutex::new(DEFAULT_SORT.to_owned()),
        }
    }

    fn display_full_title(&self) -> bool {
        self.full_title.lock().is_ok_and(|guard| *guard)
    }

    fn default_popular_sort(&self) -> String {
        self.default_sort
            .lock()
            .map_or_else(|_| DEFAULT_SORT.to_owned(), |guard| guard.clone())
    }

    fn show_language_filter(&self) -> bool {
        self.search_lang.is_empty()
    }

    fn layout(&self) -> Layout {
        if self.show_language_filter() {
            Layout {
                sort: 1,
                tags: 6,
                categories: 14,
                uploaded: 17,
                pages: 20,
                offset: 21,
                favorite: 22,
            }
        } else {
            Layout {
                sort: 1,
                tags: 6,
                categories: 13,
                uploaded: 16,
                pages: 19,
                offset: 20,
                favorite: 21,
            }
        }
    }

    fn search_state(&self, changes: &[FilterChange]) -> SearchState {
        let layout = self.layout();
        let mut texts = Vec::new();
        for (index, (kind, specific)) in TEXT_FILTERS.iter().enumerate() {
            if !self.show_language_filter() && *kind == "language" {
                continue;
            }
            texts.push(TextInput {
                position: text_position(&layout, kind, index),
                kind,
                specific,
                state: String::new(),
            });
        }
        let mut state = SearchState {
            sort: 0,
            offset: String::new(),
            favorite: false,
            texts,
        };
        for change in changes {
            if change.position == layout.sort {
                if let Some(value) = change
                    .select_state
                    .and_then(|state| usize::try_from(state).ok())
                {
                    state.sort = value;
                }
            } else if change.position == layout.offset {
                if let Some(value) = &change.text_state {
                    state.offset.clone_from(value);
                }
            } else if change.position == layout.favorite {
                if let Some(value) = change.check_box_state {
                    state.favorite = value;
                }
            } else if let Some(value) = &change.text_state
                && let Some(slot) = state
                    .texts
                    .iter_mut()
                    .find(|filter| filter.position == change.position)
            {
                slot.state.clone_from(value);
            }
        }
        state
    }

    fn search_url(&self, page: i32, query: &str, state: &SearchState) -> String {
        let query = query.replace('♀', "female").replace('♂', "male");
        let mut parts = Vec::new();
        if !query.is_empty() {
            parts.push(query);
        }
        if !self.search_lang.is_empty() {
            parts.push(format!("language:{}", self.search_lang));
        }
        parts.extend(combine_query(&state.texts));
        let queries = parts
            .iter()
            .map(|part| part.trim())
            .collect::<Vec<_>>()
            .join(" ")
            .trim()
            .to_owned();
        let queries = if queries.is_empty() {
            "pages:>0".to_owned()
        } else {
            queries
        };
        let offset_page = state
            .offset
            .trim()
            .parse::<i32>()
            .ok()
            .filter(|value| *value >= 0)
            .map_or(page, |value| value.saturating_add(page));
        let sort = SORTS.get(state.sort).map_or("", |(_, value)| *value);
        let base = if state.favorite {
            format!("{BASE_URL}/user/panel/favorites")
        } else {
            format!("{BASE_URL}/search")
        };
        format!(
            "{base}?q={}&page={offset_page}&sort={}",
            encode_component(&queries),
            encode_component(sort)
        )
    }

    async fn search_by_id(&self, id: &str) -> Result<SManga, SourceError> {
        if id.parse::<i32>().is_err() {
            return Err(SourceError::Other("Incorrect ID".to_owned()));
        }
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/d/{id}")))
            .await?
            .success()?;
        let doc = parse_document(&response);
        parse_manga_details(
            &doc,
            &response.url,
            self.display_full_title(),
            self.show_language_filter(),
        )
    }

    async fn parse_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = parse_document(&response);
        parse_mangas_page(&doc, &response.url, self.display_full_title())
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

struct Layout {
    sort: i32,
    tags: i32,
    categories: i32,
    uploaded: i32,
    pages: i32,
    offset: i32,
    favorite: i32,
}

fn text_position(layout: &Layout, kind: &str, index: usize) -> i32 {
    if index <= 6 {
        return layout
            .tags
            .saturating_add(i32::try_from(index).unwrap_or(0));
    }
    match kind {
        "language" => layout.categories.saturating_sub(1),
        "category" => layout.categories,
        "added" => layout.uploaded,
        "pages" => layout.pages,
        _ => layout
            .tags
            .saturating_add(i32::try_from(index).unwrap_or(0)),
    }
}

fn source_id(lang: &str) -> i64 {
    SOURCES
        .iter()
        .find(|(code, _)| *code == lang)
        .map_or(0, |(_, id)| *id)
}

fn filter_list(show_language: bool) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Header {
            name: "Add quote (\"...\") for exact search query match".to_owned(),
        },
        Filter::Select {
            name: "Sort by".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Separate tags with commas (,)".to_owned(),
        },
        Filter::Header {
            name: "Prepend with dash (-) to exclude".to_owned(),
        },
        Filter::Header {
            name: "Use 'Male Tags' or 'Female Tags' for specific categories. 'Tags' searches all other categories."
                .to_owned(),
        },
        text_filter("Tags"),
        text_filter("Male Tags"),
        text_filter("Female Tags"),
        text_filter("Series"),
        text_filter("Characters"),
        text_filter("Artists"),
        text_filter("Groups"),
    ];
    if show_language {
        filters.push(text_filter("Languages"));
    }
    filters.push(text_filter("Categories"));
    filters.extend([
        Filter::Header {
            name: "Uploaded valid units are h, d, w, m, y.".to_owned(),
        },
        Filter::Header {
            name: "example: >20d or <20d".to_owned(),
        },
        text_filter("Uploaded"),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Filter by pages, for example: 20 or >20 or <20".to_owned(),
        },
        text_filter("Pages"),
        text_filter("Offset results by # pages"),
        Filter::CheckBox {
            name: "Favorites only".to_owned(),
            default: false,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Search manga directly with `id:<code>`".to_owned(),
        },
    ]);
    filters
}

fn text_filter(name: &str) -> Filter {
    Filter::Text {
        name: name.to_owned(),
        default: String::new(),
    }
}

fn preference_list(full_title: bool, default_sort: &str) -> Vec<Preference> {
    vec![
        Preference::SwitchPreference {
            key: Some(PREF_FULL_TITLE.to_owned()),
            title: Some("Display full title".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(full_title),
            default: false,
        },
        Preference::ListPreference {
            key: Some(PREF_DEFAULT_SORT.to_owned()),
            title: Some("Default popular".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(default_sort.to_owned()),
            default: Some(DEFAULT_SORT.to_owned()),
            entries: POPULAR_SORTS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            entry_values: POPULAR_SORTS
                .iter()
                .map(|(_, value)| (*value).to_owned())
                .collect(),
        },
    ]
}

fn combine_query(filters: &[TextInput]) -> Vec<String> {
    let mut out = Vec::new();
    for filter in filters {
        for raw in filter
            .state
            .split(',')
            .map(str::trim)
            .filter(|raw| !raw.is_empty())
        {
            let tag = raw.to_lowercase();
            let exclude = tag.starts_with('-');
            let text = tag.strip_prefix('-').unwrap_or(&tag);
            if text.is_empty() {
                continue;
            }
            let mut built = String::new();
            if exclude {
                built.push('-');
            }
            built.push_str(filter.kind);
            built.push(':');
            if filter.kind == "pages" || filter.kind == "added" {
                built.push_str(text);
            } else {
                built.push('\'');
                built.push_str(text);
                if !filter.specific.is_empty() {
                    built.push_str(" (");
                    built.push_str(filter.specific);
                    built.push(')');
                }
                built.push('\'');
            }
            out.push(built);
        }
    }
    out
}

fn parse_mangas_page(doc: &Html, base: &str, full_title: bool) -> Result<MangasPage, SourceError> {
    let selector = parse_selector(POPULAR_SELECTOR)?;
    let mut mangas = Vec::new();
    for element in doc.select(&selector) {
        if let Some(manga) = popular_manga(element, base, full_title)? {
            mangas.push(manga);
        }
    }
    Ok(MangasPage {
        mangas,
        has_next_page: next_page_present(doc),
    })
}

fn next_page_present(doc: &Html) -> bool {
    parse_selector(NEXT_PAGE_SELECTOR).is_ok_and(|selector| doc.select(&selector).next().is_some())
}

fn popular_manga(
    element: ElementRef<'_>,
    base: &str,
    full_title: bool,
) -> Result<Option<SManga>, SourceError> {
    let Some(title) = select_first_in(element, ".title")? else {
        return Ok(None);
    };
    Ok(Some(SManga {
        url: strip_domain(&abs_url(base, element, "href")),
        title: Some(shorten_title(&own_text(title), full_title)),
        thumbnail_url: select_first_in(element, ".cover img")?.map(|image| image_url(image, base)),
        ..SManga::default()
    }))
}

fn language_tag(english_name: &str) -> Option<&'static str> {
    match english_name.trim().to_lowercase().as_str() {
        "english" => Some("en"),
        "japanese" => Some("ja"),
        "chinese" => Some("zh"),
        "korean" => Some("ko"),
        "spanish" => Some("es"),
        "french" => Some("fr"),
        "german" => Some("de"),
        "italian" => Some("it"),
        "portuguese" => Some("pt"),
        "russian" => Some("ru"),
        "vietnamese" => Some("vi"),
        "thai" => Some("th"),
        "indonesian" => Some("id"),
        "polish" => Some("pl"),
        "dutch" => Some("nl"),
        "turkish" => Some("tr"),
        "arabic" => Some("ar"),
        "ukrainian" => Some("uk"),
        "czech" => Some("cs"),
        "hungarian" => Some("hu"),
        "romanian" => Some("ro"),
        "swedish" => Some("sv"),
        "finnish" => Some("fi"),
        "danish" => Some("da"),
        "norwegian" => Some("no"),
        "greek" => Some("el"),
        "hebrew" => Some("he"),
        "hindi" => Some("hi"),
        "tagalog" => Some("tl"),
        "malay" => Some("ms"),
        "catalan" => Some("ca"),
        "esperanto" => Some("eo"),
        "latin" => Some("la"),
        _ => None,
    }
}
fn parse_manga_details(
    doc: &Html,
    response_url: &str,
    full_title: bool,
    all: bool,
) -> Result<SManga, SourceError> {
    let full = select_first(doc, "#main-info h1")?.map_or_default(jsoup_text);
    let authors = tag_names(doc, "groups")?;
    let artists = tag_names(doc, "artists")?;
    let authors = if authors.is_empty() {
        None
    } else {
        Some(authors.join(", "))
    };
    let artists = if artists.is_empty() {
        None
    } else {
        Some(artists.join(", "))
    };
    let genres = get_tags(doc)?;
    let title = shorten_title(&full, full_title);

    let mut builder = markdown::Builder::new();
    builder.field("Pages", get_num_pages(doc)?);
    builder.field_list("Categories", &tag_names(doc, "category")?);
    builder.field_list("Groups", &tag_names(doc, "groups")?);
    builder.field_list("Series", &tag_names(doc, "series")?);
    builder.field_list("Characters", &tag_names(doc, "characters")?);
    builder.field_list("Languages", &tag_names(doc, "language")?);
    builder.links("Code", &get_codes(doc)?);
    let alt = if full == title {
        Vec::new()
    } else {
        vec![full]
    };
    builder.alt_titles("Full Title", &alt);

    Ok(SManga {
        url: strip_domain(response_url),
        title: Some(title),
        author: authors.clone().or_else(|| artists.clone()),
        artist: artists.or(authors),
        description: builder.build(),
        alt_titles: alt,
        language: if all {
            ext_common::metadata::to_manga_language(
                tag_names(doc, "language")?
                    .iter()
                    .filter_map(|s| language_tag(s)),
            )
        } else {
            None
        },
        external_links: get_codes(doc)?
            .into_iter()
            .map(|(label, url)| ext_common::api::ExternalLink {
                label,
                url,
                language: None,
            })
            .collect(),
        extra_info: [
            ("Pages", get_num_pages(doc)?),
            ("Categories", Some(tag_names(doc, "category")?.join(", "))),
            ("Groups", Some(tag_names(doc, "groups")?.join(", "))),
            ("Series", Some(tag_names(doc, "series")?.join(", "))),
            ("Characters", Some(tag_names(doc, "characters")?.join(", "))),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            value
                .filter(|s| !s.trim().is_empty())
                .map(|value| ext_common::api::ExtraInfo {
                    label: label.to_owned(),
                    value,
                })
        })
        .collect(),
        genre: Some(genres.join(", ")),
        genres,
        thumbnail_url: select_first(doc, "#main-info img")?
            .map(|image| image_url(image, response_url)),
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapter_list(doc: &Html, chapter_url: &str) -> Vec<SChapter> {
    vec![SChapter {
        url: strip_domain(chapter_url),
        name: "Chapter".to_owned(),
        date_upload: get_time(doc),
        ..SChapter::default()
    }]
}

fn tag_names(doc: &Html, path: &str) -> Result<Vec<String>, SourceError> {
    let selector = format!("#main-info a[href*=\"/{path}/\"]");
    Ok(select_all(doc, &selector)?
        .iter()
        .map(|element| clean_tag(&jsoup_text(*element)))
        .collect())
}

fn get_tags(doc: &Html) -> Result<Vec<String>, SourceError> {
    let mut tags = select_all(doc, "#main-info .tag-tags a.name")?
        .iter()
        .map(|element| clean_tag(&jsoup_text(*element)))
        .collect::<Vec<_>>();
    tags.sort();
    Ok(tags)
}

fn get_num_pages(doc: &Html) -> Result<Option<String>, SourceError> {
    for container in select_all(doc, "#main-info div.tag-container")? {
        if own_text(container).to_lowercase().contains("pages:") {
            let span = container
                .select(&parse_selector("span")?)
                .next()
                .map(jsoup_text);
            return Ok(span.map(|text| clean_tag(&text)));
        }
    }
    Ok(None)
}

fn get_time(doc: &Html) -> i64 {
    select_first(doc, "#main-info time")
        .ok()
        .flatten()
        .and_then(|element| element.attr("datetime").map(str::to_owned))
        .and_then(|datetime| DateTime::parse_from_rfc3339(&datetime).ok())
        .map_or(0, |date| date.timestamp_millis())
}

fn get_codes(doc: &Html) -> Result<Vec<(String, String)>, SourceError> {
    let mut codes = Vec::new();
    for element in select_all(doc, "#main-info h3 > strong")? {
        let text = jsoup_text(element);
        let Some(first) = text.chars().next() else {
            continue;
        };
        let id: String = text.chars().skip(1).collect();
        match first {
            'd' => codes.push((format!("3Hentai #{id}"), format!("{BASE_URL}/d/{id}"))),
            'g' => codes.push((
                format!("nhentai #{id}"),
                format!("https://nhentai.net/g/{id}"),
            )),
            _ => {}
        }
    }
    Ok(codes)
}

fn image_url(element: ElementRef<'_>, base: &str) -> String {
    let absolute = element
        .attr("data-src")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| resolve_href(base, value));
    let url = match absolute {
        Some(url) if !url.is_empty() => url,
        _ => abs_url(base, element, "src"),
    };
    url.replace("t.", ".")
}

fn shorten_title(title: &str, full_title: bool) -> String {
    if full_title {
        return title.trim().to_owned();
    }
    let shortened = match &*SHORT_TITLE {
        Some(pattern) => pattern.replace_all(title, "").into_owned(),
        None => title.to_owned(),
    };
    let shortened = shortened.trim().to_owned();
    if shortened.is_empty() {
        title.trim().to_owned()
    } else {
        shortened
    }
}

fn clean_tag(text: &str) -> String {
    let text = text.replace("(female)", "♀").replace("(male)", "♂");
    let text = match &*BRACKETS {
        Some(pattern) => pattern.replace_all(&text, "").into_owned(),
        None => text,
    };
    capitalize_each(text.trim())
}

fn capitalize_each(text: &str) -> String {
    text.split(' ')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => {
                    let mut capitalized = String::new();
                    capitalized.extend(first.to_uppercase());
                    capitalized.push_str(chars.as_str());
                    capitalized
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn encode_component(value: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn parse_document(response: &Response) -> Html {
    Html::parse_document(&decode_html(&response.body))
}

fn decode_html(body: &[u8]) -> String {
    let head = body.get(..4096).unwrap_or(body);
    if let Some(pattern) = &*META_CHARSET
        && let Some(captures) = pattern.captures(&String::from_utf8_lossy(head))
        && let Some(charset) = captures.get(1)
        && matches!(
            charset.as_str().to_ascii_lowercase().as_str(),
            "iso-8859-1" | "iso8859-1" | "latin1" | "latin-1"
        )
    {
        return body.iter().map(|byte| char::from(*byte)).collect();
    }
    String::from_utf8_lossy(body).into_owned()
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn select_all<'a>(scope: &'a Html, css: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let selector = parse_selector(css)?;
    Ok(scope.select(&selector).collect())
}

fn select_first<'a>(scope: &'a Html, css: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let selector = parse_selector(css)?;
    Ok(scope.select(&selector).next())
}

fn select_first_in<'a>(
    scope: ElementRef<'a>,
    css: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    let selector = parse_selector(css)?;
    Ok(scope.select(&selector).next())
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    normalize_whitespace(&element.text().collect::<String>())
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    normalize_whitespace(&raw)
}

fn normalize_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_was_space = true;
    for ch in raw.chars() {
        if ch.is_ascii_whitespace() || u32::from(ch) == 0x00A0 {
            if !last_was_space {
                out.push(' ');
                last_was_space = true;
            }
        } else if u32::from(ch) != 0x200B {
            out.push(ch);
            last_was_space = false;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

fn abs_url(base: &str, element: ElementRef<'_>, attr: &str) -> String {
    let Some(value) = element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    resolve_href(base, value)
}

fn resolve_href(base: &str, href: &str) -> String {
    if href.is_empty() {
        return String::new();
    }
    if let Some(rest) = href.strip_prefix("//") {
        let scheme = base.split("://").next().unwrap_or("https");
        return format!("{scheme}://{rest}");
    }
    if href.contains("://") {
        return href.to_owned();
    }
    if href.starts_with('/') {
        if let Some(scheme_end) = base.find("://") {
            let rest = &base[scheme_end + 3..];
            let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            return format!("{}{href}", &base[..scheme_end + 3 + host_end]);
        }
        return href.to_owned();
    }
    let without_fragment = base.split('#').next().unwrap_or(base);
    if href.starts_with('?') {
        let path = without_fragment
            .split('?')
            .next()
            .unwrap_or(without_fragment);
        return format!("{path}{href}");
    }
    let guard = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    let head = match guard.rfind('/') {
        Some(index) => &guard[..=index],
        None => guard,
    };
    format!("{head}{href}")
}

fn strip_domain(raw: &str) -> String {
    let Some((_, rest)) = raw.split_once("://") else {
        return raw.to_owned();
    };
    match rest.find('/') {
        Some(index) => rest[index..].to_owned(),
        None => "/".to_owned(),
    }
}

#[async_trait]
impl Source for Hentai3 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list(self.show_language_filter()))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(preference_list(
            self.display_full_title(),
            &self.default_popular_sort(),
        ))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        match (position, value) {
            (0, PrefValue::Bool(enabled)) => {
                if let Ok(mut guard) = self.full_title.lock() {
                    *guard = enabled;
                }
            }
            (1, PrefValue::Text(sort)) => {
                if POPULAR_SORTS.iter().any(|(_, value)| *value == sort)
                    && let Ok(mut guard) = self.default_sort.lock()
                {
                    *guard = sort;
                }
            }
            _ => {}
        }
        Ok(preference_list(
            self.display_full_title(),
            &self.default_popular_sort(),
        ))
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let sort = self.default_popular_sort();
        let url = if self.search_lang.is_empty() {
            format!(
                "{BASE_URL}/search?q={}&sort={}&page={page}",
                encode_component("pages:>0"),
                encode_component(&sort)
            )
        } else if page == 1 {
            format!(
                "{BASE_URL}/language/{}?sort={}",
                self.search_lang,
                encode_component(&sort)
            )
        } else {
            format!(
                "{BASE_URL}/language/{}/{page}?sort={}",
                self.search_lang,
                encode_component(&sort)
            )
        };
        self.parse_page(url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = if self.search_lang.is_empty() {
            format!(
                "{BASE_URL}/search?q={}&page={page}",
                encode_component("pages:>0")
            )
        } else {
            format!("{BASE_URL}/language/{}/{page}", self.search_lang)
        };
        self.parse_page(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(id) = query.strip_prefix(ID_PREFIX) {
            let manga = self.search_by_id(id.trim()).await?;
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }
        let state = self.search_state(changes);
        let url = self.search_url(page, query, &state);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = parse_document(&response);
        if response.url.contains("/login") {
            let login = select_first(&doc, "input[value='Login to my account']")?;
            if login.is_some() {
                return Err(SourceError::Other(
                    "Log in via WebView to view favorites".to_owned(),
                ));
            }
        }
        parse_mangas_page(&doc, &response.url, self.display_full_title())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_url = format!("{BASE_URL}{}", manga.url);
        let response = self.net.send(Request::get(manga_url)).await?.success()?;
        let doc = parse_document(&response);
        let details = parse_manga_details(
            &doc,
            &response.url,
            self.display_full_title(),
            self.show_language_filter(),
        )?;
        let chapters = parse_chapter_list(&doc, &response.url);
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
        let url = format!("{BASE_URL}{}", chapter.url);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = parse_document(&response);
        let mut pages = Vec::new();
        for image in select_all(&doc, "#thumbnail-gallery .single-thumb a > img")? {
            pages.push(Page {
                index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url(image, &response.url)),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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
    fn titles_lose_bracketed_segments() {
        assert_eq!(
            shorten_title(
                "[KAROMIX (karory)] HARLEM SUMMER -Seiso Bitch na Miko Senpai 2- [Chinese] [绅士仓库汉化]",
                false
            ),
            "HARLEM SUMMER -Seiso Bitch na Miko Senpai 2-"
        );
        assert_eq!(shorten_title("HARLEM SUMMER", true), "HARLEM SUMMER");
        assert_eq!(shorten_title("[x]", false), "[x]");
    }

    #[test]
    fn tags_are_cleaned_and_capitalized() {
        assert_eq!(clean_tag("blowjob (female)"), "Blowjob ♀");
        assert_eq!(clean_tag("ffm threesome"), "Ffm Threesome");
        assert_eq!(clean_tag("x-ray (female)"), "X-ray ♀");
        assert_eq!(clean_tag("doujinshi"), "Doujinshi");
    }

    #[test]
    fn advanced_queries_are_assembled_in_filter_order() {
        let filters = [
            TextInput {
                position: 6,
                kind: "tag",
                specific: "",
                state: "A, -b".to_owned(),
            },
            TextInput {
                position: 7,
                kind: "tag",
                specific: "male",
                state: "c".to_owned(),
            },
            TextInput {
                position: 20,
                kind: "pages",
                specific: "",
                state: ">20".to_owned(),
            },
        ];
        assert_eq!(
            combine_query(&filters),
            vec!["tag:'a'", "-tag:'b'", "tag:'c (male)'", "pages:>20"]
        );
    }

    #[test]
    fn search_urls_encode_the_query() {
        let source = Hentai3::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        let state = SearchState {
            sort: 0,
            offset: String::new(),
            favorite: false,
            texts: Vec::new(),
        };
        assert_eq!(
            source.search_url(1, "love", &state),
            "https://3hentai.net/search?q=love%20language%3Aenglish&page=1&sort="
        );
        assert_eq!(
            source.search_url(2, "", &state),
            "https://3hentai.net/search?q=language%3Aenglish&page=2&sort="
        );
    }

    #[test]
    fn chapter_and_page_urls_stay_relative() {
        assert_eq!(strip_domain("https://3hentai.net/d/495764"), "/d/495764");
        assert_eq!(
            image_url(
                scraper::Html::parse_document("<img src=\"https://s9.3hentai.net/d1/1t.jpg\">")
                    .select(&parse_selector("img").expect("selector"))
                    .next()
                    .expect("image"),
                BASE_URL
            ),
            "https://s9.3hentai.net/d1/1.jpg"
        );
    }
}
