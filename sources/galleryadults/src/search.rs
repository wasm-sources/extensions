use std::sync::LazyLock;

use ext_common::api::{Filter, FilterChange};
use regex::Regex;
use url::form_urlencoded;

use crate::sites::{Quirk, Site};

static SPECIAL_CHARS_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"[^a-zA-Z0-9"]+([a-zA-Z0-9"])"#).ok());
static WHITESPACE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s+").ok());

const LANGUAGE_URIS: &[(&str, &str)] = &[
    ("english", "en"),
    ("japanese", "jp"),
    ("spanish", "es"),
    ("french", "fr"),
    ("korean", "kr"),
    ("german", "de"),
    ("russian", "ru"),
];

#[derive(Default)]
pub(crate) struct FilterLayout {
    pub sort: Option<usize>,
    pub categories: Option<usize>,
    pub adv_tags: Option<usize>,
    pub adv_parodies: Option<usize>,
    pub adv_artists: Option<usize>,
    pub adv_characters: Option<usize>,
    pub adv_groups: Option<usize>,
    pub speechless: Option<usize>,
    pub favorite: Option<usize>,
    pub random: Option<usize>,
    pub exclude: Option<usize>,
    pub page_count: Option<usize>,
}

pub(crate) struct SearchState {
    pub sort_state: usize,
    pub categories: Vec<bool>,
    pub adv_tags: String,
    pub adv_parodies: String,
    pub adv_artists: String,
    pub adv_characters: String,
    pub adv_groups: String,
    pub speechless: bool,
    pub favorite: bool,
    pub random: bool,
    pub exclude: String,
    pub min_pages: Option<i32>,
    pub max_pages: Option<i32>,
}

impl SearchState {
    pub(crate) fn has_advanced(&self) -> bool {
        [
            &self.adv_tags,
            &self.adv_parodies,
            &self.adv_artists,
            &self.adv_characters,
            &self.adv_groups,
        ]
        .iter()
        .any(|s| !s.trim().is_empty())
    }
}

pub(crate) fn sort_orders(site: &Site) -> Vec<(&'static str, &'static str)> {
    if site.has_quirk(Quirk::FiltersHentaiName) {
        return vec![("Relevance", ""), ("Date", "date"), ("Popular", "popular")];
    }
    if site.has_quirk(Quirk::NhentaiToSearch) {
        return vec![
            ("Relevance", "relevance"),
            ("Newest", "newest"),
            ("Most favorited", "most-favorited"),
            ("Most Liked", "most-liked"),
        ];
    }
    let mut orders = vec![("Popular", "pp"), ("Latest", "lt")];
    if site.use_intermediate_search || site.support_advanced_search {
        orders.push(("Downloads", "dl"));
        orders.push(("Top Rated", "tr"));
    }
    if site.has_quirk(Quirk::HentaiFoxSidebar) {
        orders.push(("Top Rated", "top_rated"));
        orders.push(("Most Faved", "top_faved"));
        orders.push(("Most Fapped", "top_fapped"));
        orders.push(("Most Downloaded", "top_downloaded"));
    }
    orders
}

pub(crate) fn build_filters(site: &Site) -> (Vec<Filter>, FilterLayout) {
    let mut filters = Vec::new();
    let mut layout = FilterLayout::default();
    if site.has_quirk(Quirk::EmptyFilters) {
        return (filters, layout);
    }
    if site.has_quirk(Quirk::FiltersHentaiName) {
        filters.push(Filter::Header {
            name: "Sorting applies to text search".to_owned(),
        });
        layout.sort = Some(filters.len());
        filters.push(Filter::Select {
            name: "Sort By".to_owned(),
            values: sort_orders(site)
                .into_iter()
                .map(|(label, _)| label.to_owned())
                .collect(),
            default: 0,
        });
        layout.random = Some(filters.len());
        filters.push(Filter::CheckBox {
            name: "Random manga".to_owned(),
            default: false,
        });
        return (filters, layout);
    }
    if site.has_quirk(Quirk::NhentaiToSearch) {
        layout.exclude = Some(filters.len());
        filters.push(Filter::Text {
            name: "Exclude Tags (seperate by comma)".to_owned(),
            default: String::new(),
        });
        layout.page_count = Some(filters.len());
        filters.push(Filter::Group {
            name: "Pages".to_owned(),
            filters: vec![
                Filter::Text {
                    name: "Min".to_owned(),
                    default: String::new(),
                },
                Filter::Text {
                    name: "Max".to_owned(),
                    default: String::new(),
                },
            ],
        });
    }
    for header in &site.extra_filter_headers {
        filters.push(Filter::Header {
            name: header.clone(),
        });
    }
    if site.use_intermediate_search {
        filters.push(Filter::Header {
            name: "HINT: Separate search term with comma (,)".to_owned(),
        });
    }
    layout.sort = Some(filters.len());
    filters.push(Filter::Select {
        name: "Sort By".to_owned(),
        values: sort_orders(site)
            .into_iter()
            .map(|(label, _)| label.to_owned())
            .collect(),
        default: 0,
    });
    append_extra_filters(site, &mut filters, &mut layout);
    (filters, layout)
}

fn append_extra_filters(site: &Site, filters: &mut Vec<Filter>, layout: &mut FilterLayout) {
    if site.use_intermediate_search || site.support_advanced_search {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        layout.categories = Some(filters.len());
        filters.push(Filter::Group {
            name: "Categories".to_owned(),
            filters: site
                .categories
                .iter()
                .map(|c| Filter::CheckBox {
                    name: c.name.clone(),
                    default: true,
                })
                .collect(),
        });
    }
    if site.support_advanced_search {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: "Advanced filters will ignore query search. Separate terms by comma (,) and precede term with minus (-) to exclude.".to_owned(),
        });
        layout.adv_tags = Some(filters.len());
        filters.push(Filter::Text {
            name: "Tags".to_owned(),
            default: String::new(),
        });
        layout.adv_parodies = Some(filters.len());
        filters.push(Filter::Text {
            name: "Parodies".to_owned(),
            default: String::new(),
        });
        layout.adv_artists = Some(filters.len());
        filters.push(Filter::Text {
            name: "Artists".to_owned(),
            default: String::new(),
        });
        layout.adv_characters = Some(filters.len());
        filters.push(Filter::Text {
            name: "Characters".to_owned(),
            default: String::new(),
        });
        layout.adv_groups = Some(filters.len());
        filters.push(Filter::Text {
            name: "Groups".to_owned(),
            default: String::new(),
        });
    }
    filters.push(Filter::Separator {
        name: String::new(),
    });
    if site.support_speechless {
        layout.speechless = Some(filters.len());
        filters.push(Filter::CheckBox {
            name: "Show speechless items only".to_owned(),
            default: false,
        });
    }
    layout.favorite = Some(filters.len());
    filters.push(Filter::CheckBox {
        name: "Show favorites only (login via WebView)".to_owned(),
        default: false,
    });
    if !site.has_quirk(Quirk::NoRandomFilter) {
        layout.random = Some(filters.len());
        filters.push(Filter::CheckBox {
            name: "Random manga".to_owned(),
            default: false,
        });
    }
    if site.supports_filter_fetching {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        });
    }
}

pub(crate) fn decode_search_state(site: &Site, changes: &[FilterChange]) -> SearchState {
    let (_, layout) = build_filters(site);
    let mut state = SearchState {
        sort_state: 0,
        categories: vec![true; site.categories.len()],
        adv_tags: String::new(),
        adv_parodies: String::new(),
        adv_artists: String::new(),
        adv_characters: String::new(),
        adv_groups: String::new(),
        speechless: false,
        favorite: false,
        random: false,
        exclude: String::new(),
        min_pages: None,
        max_pages: None,
    };
    for change in changes {
        apply_change(&layout, &mut state, change);
    }
    state
}

fn apply_change(layout: &FilterLayout, state: &mut SearchState, change: &FilterChange) {
    let pos = usize::try_from(change.position).ok();
    if pos == layout.sort
        && let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok())
    {
        state.sort_state = idx;
    } else if pos == layout.categories
        && let Some(child) = change.group_change.as_deref()
        && let Some(val) = child.check_box_state
        && let Some(child_pos) = usize::try_from(child.position).ok()
        && let Some(slot) = state.categories.get_mut(child_pos)
    {
        *slot = val;
    } else if pos == layout.speechless
        && let Some(val) = change.check_box_state
    {
        state.speechless = val;
    } else if pos == layout.favorite
        && let Some(val) = change.check_box_state
    {
        state.favorite = val;
    } else if pos == layout.random
        && let Some(val) = change.check_box_state
    {
        state.random = val;
    } else if pos == layout.exclude
        && let Some(val) = &change.text_state
    {
        state.exclude.clone_from(val);
    } else if pos == layout.page_count
        && let Some(child) = change.group_change.as_deref()
        && let Some(val) = &child.text_state
    {
        let parsed = val.trim().parse::<i32>().ok();
        if child.position == 0 {
            state.min_pages = parsed;
        } else if child.position == 1 {
            state.max_pages = parsed;
        }
    } else if let Some(val) = &change.text_state {
        if pos == layout.adv_tags {
            state.adv_tags.clone_from(val);
        } else if pos == layout.adv_parodies {
            state.adv_parodies.clone_from(val);
        } else if pos == layout.adv_artists {
            state.adv_artists.clone_from(val);
        } else if pos == layout.adv_characters {
            state.adv_characters.clone_from(val);
        } else if pos == layout.adv_groups {
            state.adv_groups.clone_from(val);
        }
    }
}

pub(crate) fn add_page_uri(url: &str, page: i32, site: &Site) -> String {
    if site.has_quirk(Quirk::PageUriHentaiFox) {
        return if url.contains('?') {
            format!("{url}&page={page}")
        } else {
            format!("{url}/pag/{page}/")
        };
    }
    if site.has_quirk(Quirk::PageUriQueryP) {
        let sep = if url.contains('?') { '&' } else { '?' };
        return format!("{url}{sep}p={page}");
    }
    let sep = if url.contains('?') { "&" } else { "/?" };
    format!("{}{sep}page={page}", url.trim_matches('/'))
}

pub(crate) fn popular_manga_url(base_url: &str, site: &Site) -> String {
    if site.has_quirk(Quirk::BrowsePathNew) {
        return format!("{base_url}/new/");
    }
    if site.has_quirk(Quirk::NhentaiToSearch) {
        let state = default_search_state(site, 2);
        return nhentaito_search_url(base_url, site, "", &state);
    }
    let manga_lang = site.manga_lang();
    if manga_lang.is_empty() {
        if site.has_quirk(Quirk::PopularMultiUsesBasicSearch) {
            return basic_search_url(base_url, site, "", 0);
        }
        if site.has_quirk(Quirk::MultiUsesSearchEndpoint) {
            return format!("{base_url}/search/?sort=popular");
        }
    }
    let mut url = format!("{base_url}/");
    if !manga_lang.is_empty() {
        url.push_str("language/");
        url.push_str(manga_lang);
        url.push('/');
    }
    if site.supports_latest {
        url.push_str("popular");
    }
    url
}

pub(crate) fn latest_updates_url(base_url: &str, site: &Site) -> String {
    if site.has_quirk(Quirk::BrowsePathNew) {
        return format!("{base_url}/new/");
    }
    if site.has_quirk(Quirk::NhentaiToSearch) {
        let state = default_search_state(site, 1);
        return nhentaito_search_url(base_url, site, "", &state);
    }
    let manga_lang = site.manga_lang();
    if manga_lang.is_empty() && site.has_quirk(Quirk::MultiUsesSearchEndpoint) {
        return format!("{base_url}/search/");
    }
    let mut url = format!("{base_url}/");
    if !manga_lang.is_empty() {
        url.push_str("language/");
        url.push_str(manga_lang);
    }
    url
}

pub(crate) fn speechless_search_url(base_url: &str, site: &Site, sort_state: usize) -> String {
    let mut url = format!("{base_url}/language/speechless");
    if sort_state == 0 && !site.search_popular_path.is_empty() {
        url.push('/');
        url.push_str(&site.search_popular_path);
    }
    url
}

pub(crate) fn basic_search_url(
    base_url: &str,
    site: &Site,
    query: &str,
    sort_state: usize,
) -> String {
    if site.has_quirk(Quirk::SearchPathSlug) {
        let orders = sort_orders(site);
        let sort = orders.get(sort_state).map_or("", |(_, v)| *v);
        let slug = WHITESPACE_RE.as_ref().map_or_else(
            || query.trim().to_lowercase(),
            |re| {
                re.replace_all(&query.trim().to_lowercase(), "-")
                    .into_owned()
            },
        );
        let mut url = format!("{base_url}/search/{slug}/");
        if !sort.is_empty() {
            url.push_str("?sort=");
            url.push_str(sort);
        }
        return url;
    }
    if site.has_quirk(Quirk::SimpleQuerySearch) {
        let encoded: String = form_urlencoded::Serializer::new(String::new())
            .append_pair("q", query)
            .finish();
        return format!("{base_url}/search?{encoded}");
    }
    let q = build_query_string(query, site).replace('"', "%22");
    let mut url = format!("{base_url}/search/?{}={q}", site.basic_search_key);
    if sort_state == 0 {
        url.push_str("&sort=popular");
    }
    url
}

pub(crate) fn nhentaito_search_url(
    base_url: &str,
    site: &Site,
    query: &str,
    state: &SearchState,
) -> String {
    let orders = sort_orders(site);
    let mut ser = form_urlencoded::Serializer::new(String::new());
    ser.append_pair("q", if query.is_empty() { "*" } else { query });
    if let Some((_, sort)) = orders.get(state.sort_state) {
        ser.append_pair("sort", sort);
    }
    ser.append_pair("exclude", &state.exclude);
    if let Some(min) = state.min_pages {
        ser.append_pair("min_pages", &min.to_string());
    }
    if let Some(max) = state.max_pages {
        ser.append_pair("max_pages", &max.to_string());
    }
    ser.append_pair("lang", site.manga_lang());
    format!("{base_url}/search?{}", ser.finish())
}

pub(crate) fn intermediate_search_url(
    base_url: &str,
    site: &Site,
    query: &str,
    state: &SearchState,
) -> String {
    let mut params = common_search_params(site, state);
    let q = build_query_string(query, site).replace('"', "%22");
    params.push(format!("{}={q}", site.intermediate_search_key));
    format!("{base_url}/search/?{}", params.join("&"))
}

pub(crate) fn advanced_search_url(base_url: &str, site: &Site, state: &SearchState) -> String {
    let mut params = common_search_params(site, state);
    let mut keys = Vec::new();
    for (key, raw) in [
        ("tag", &state.adv_tags),
        ("parody", &state.adv_parodies),
        ("artist", &state.adv_artists),
        ("character", &state.adv_characters),
        ("group", &state.adv_groups),
    ] {
        let normalized = replace_spaces_not_after_comma(raw.trim());
        for part in normalized.split(',') {
            let (neg, rest) = part.strip_prefix('-').map_or((false, part), |r| (true, r));
            let term = rest.trim_matches('"');
            if !term.is_empty() {
                let prefix = if neg { "-" } else { "%2B" };
                keys.push(format!("{prefix}{key}:\"{term}\""));
            }
        }
    }
    let encoded_keys = keys.join("+").replace('"', "%22");
    params.push(format!("{}={encoded_keys}", site.advanced_search_key));
    format!(
        "{base_url}/{}/?{}",
        site.advanced_search_uri,
        params.join("&")
    )
}

fn common_search_params(site: &Site, state: &SearchState) -> Vec<String> {
    let mut params = Vec::new();
    for (index, (_, uri)) in sort_orders(site).into_iter().enumerate() {
        params.push(format!("{uri}={}", to_binary(state.sort_state == index)));
    }
    for (cat, &enabled) in site.categories.iter().zip(&state.categories) {
        params.push(format!("{}={}", cat.uri, to_binary(enabled)));
    }
    let manga_lang = site.manga_lang();
    for &(lang_name, uri) in LANGUAGE_URIS {
        let on = manga_lang == lang_name || manga_lang.is_empty();
        params.push(format!("{uri}={}", to_binary(on)));
    }
    params
}

fn default_search_state(site: &Site, sort_state: usize) -> SearchState {
    SearchState {
        sort_state,
        categories: vec![true; site.categories.len()],
        adv_tags: String::new(),
        adv_parodies: String::new(),
        adv_artists: String::new(),
        adv_characters: String::new(),
        adv_groups: String::new(),
        speechless: false,
        favorite: false,
        random: false,
        exclude: String::new(),
        min_pages: None,
        max_pages: None,
    }
}

fn to_binary(val: bool) -> &'static str {
    if val { "1" } else { "0" }
}

pub(crate) fn build_query_string(query: &str, site: &Site) -> String {
    if site.has_quirk(Quirk::HentaiFoxQuery) {
        return [query, site.manga_lang()]
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .map(|item| {
                let trimmed = item.trim();
                SPECIAL_CHARS_RE.as_ref().map_or_else(
                    || trimmed.to_owned(),
                    |re| re.replace_all(trimmed, "+$1").into_owned(),
                )
            })
            .collect::<Vec<_>>()
            .join("+");
    }
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    replace_spaces_not_after_comma(trimmed)
}

pub(crate) fn replace_spaces_not_after_comma(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut prev: Option<char> = None;
    while let Some(c) = chars.next() {
        if c.is_whitespace() {
            if prev == Some(',') {
                if c != ' ' {
                    out.push(c);
                }
            } else {
                out.push('+');
                while chars.peek().is_some_and(|n| n.is_whitespace()) {
                    chars.next();
                }
            }
        } else {
            out.push(c);
        }
        prev = Some(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::site;

    #[test]
    fn replaces_spaces_not_after_comma() {
        assert_eq!(
            replace_spaces_not_after_comma("big cat, small dog"),
            "big+cat,small+dog"
        );
        assert_eq!(replace_spaces_not_after_comma("a,  b"), "a,+b");
        assert_eq!(
            replace_spaces_not_after_comma("hello   world"),
            "hello+world"
        );
    }

    #[test]
    fn builds_advanced_search_url() {
        let cfg = site("imhentai").unwrap();
        let mut state = default_search_state(&cfg, 0);
        state.adv_tags = "big cat, -small dog".to_owned();
        let url = advanced_search_url("https://imhentai.xxx", &cfg, &state);
        assert!(url.starts_with("https://imhentai.xxx/advsearch/?pp=1&lt=0&dl=0&tr=0"));
        assert!(url.ends_with("&key=%2Btag:%22big+cat%22+-tag:%22small+dog%22"));
    }

    #[test]
    fn builds_nhentaito_and_hentainame_search_urls() {
        let to = site("nhentaito").unwrap();
        let mut state = default_search_state(&to, 2);
        state.exclude = "yaoi".to_owned();
        state.min_pages = Some(10);
        let url = nhentaito_search_url("https://nhentai.to", &to, "", &state);
        assert_eq!(
            url,
            "https://nhentai.to/search?q=*&sort=most-favorited&exclude=yaoi&min_pages=10&lang=english"
        );

        let name = site("hentainame").unwrap();
        assert_eq!(
            basic_search_url("https://www.hentai.name", &name, "Hello World", 2),
            "https://www.hentai.name/search/hello-world/?sort=popular"
        );
    }
}
