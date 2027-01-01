use std::fmt::Write as _;
use std::sync::LazyLock;

use chrono::{NaiveDate, TimeZone};
use chrono_tz::Asia::Seoul;
use ext_common::api::{Filter, MangasPage, SChapter, SManga, SourceError};
use regex::Regex;
use scraper::{Html, Selector};
use url::Url;

use crate::html::{abs_url, jsoup_text, own_text, parse_selector, whole_text};

pub(crate) const DEFAULT_BASE_URL: &str = "https://newxtoon5.com";
pub(crate) const PREF_OVERRIDE_BASE_URL: &str = "overrideBaseUrl";
pub(crate) const PREF_TITLE: &str = "Custom Base URL";
pub(crate) const PREF_DIALOG_MESSAGE: &str = "Leave blank to use the default URL.";

pub(crate) struct UriPartFilter {
    pub name: &'static str,
    pub param: &'static str,
    pub options: &'static [(&'static str, Option<&'static str>)],
}

pub(crate) const SORTS: UriPartFilter = UriPartFilter {
    name: "정렬",
    param: "sort",
    options: &[("인기순", Some("popular")), ("최신순", Some("latest"))],
};

pub(crate) const CATEGORIES: UriPartFilter = UriPartFilter {
    name: "분류",
    param: "category",
    options: &[
        ("전체", None),
        ("일반만화", Some("일반만화")),
        ("BL·GL", Some("BL·GL")),
        ("성인만화", Some("성인")),
    ],
};

pub(crate) const GENRES: UriPartFilter = UriPartFilter {
    name: "장르",
    param: "genre",
    options: &[
        ("전체", None),
        ("로맨스", Some("1")),
        ("판타지", Some("2")),
        ("액션", Some("3")),
        ("드라마", Some("4")),
        ("개그/코미디", Some("6")),
        ("로맨스판타지", Some("2739")),
        ("무협/사극", Some("2743")),
        ("성장물", Some("2753")),
        ("복수", Some("2754")),
        ("빙의", Some("2757")),
        ("달달물", Some("2771")),
        ("먼치킨", Some("2772")),
        ("소설원작", Some("2774")),
        ("왕족/귀족", Some("2777")),
        ("성장", Some("2874")),
        ("능력녀", Some("2902")),
        ("로맨틱코미디", Some("2903")),
        ("다정남", Some("2904")),
        ("능력남", Some("2905")),
        ("완결로맨스", Some("3266")),
    ],
};

pub(crate) const PLATFORMS: UriPartFilter = UriPartFilter {
    name: "플랫폼",
    param: "platform",
    options: &[
        ("전체", None),
        ("카카오페이지", Some("kakao-page")),
        ("네이버", Some("naver")),
        ("레진코믹스", Some("lezhin")),
        ("리디", Some("ridi")),
        ("탑툰", Some("toptoon")),
        ("봄툰", Some("bomtoon")),
        ("미스터블루", Some("mrblue")),
        ("투믹스", Some("toomics")),
        ("피너툰", Some("peanutoon")),
        ("코미코", Some("comico")),
    ],
};

pub(crate) const STATUSES: UriPartFilter = UriPartFilter {
    name: "상태",
    param: "status",
    options: &[
        ("전체", None),
        ("연재중", Some("연재중")),
        ("완결", Some("완결")),
    ],
};

pub(crate) const WEEKDAYS: UriPartFilter = UriPartFilter {
    name: "요일",
    param: "weekday",
    options: &[
        ("전체", None),
        ("월", Some("월")),
        ("화", Some("화")),
        ("수", Some("수")),
        ("목", Some("목")),
        ("금", Some("금")),
        ("토", Some("토")),
        ("일", Some("일")),
    ],
};

pub(crate) const FILTERS: &[&UriPartFilter] = &[
    &SORTS,
    &CATEGORIES,
    &GENRES,
    &PLATFORMS,
    &STATUSES,
    &WEEKDAYS,
];

static DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([0-9]{4})\.([0-9]{2})\.([0-9]{2})$").ok());

pub(crate) fn build_filters() -> Vec<Filter> {
    let mut filters = vec![Filter::Header {
        name: "검색어 입력 시 필터는 무시됩니다".to_owned(),
    }];
    for filter in FILTERS {
        filters.push(Filter::Select {
            name: filter.name.to_owned(),
            values: filter
                .options
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        });
    }
    filters
}

#[must_use]
pub(crate) fn filter_value(filter: &UriPartFilter, state: Option<i32>) -> Option<&'static str> {
    let index = state
        .and_then(|value| usize::try_from(value).ok())
        .filter(|index| *index < filter.options.len())
        .unwrap_or(0);
    filter.options.get(index)?.1
}

#[must_use]
pub(crate) fn encode_query(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[must_use]
pub(crate) fn comics_url(base: &str, sort: &str, page: i32) -> String {
    format!("{base}/comics?sort={}&page={page}", encode_query(sort))
}

#[must_use]
pub(crate) fn filtered_comics_url(base: &str, pairs: &[(&str, &str)], page: i32) -> String {
    let mut url = format!("{base}/comics");
    let mut separator = '?';
    for (key, value) in pairs {
        let _formatted = write!(
            url,
            "{separator}{}={}",
            encode_query(key),
            encode_query(value)
        );
        separator = '&';
    }
    let _formatted = write!(url, "{separator}page={page}");
    url
}

#[must_use]
pub(crate) fn search_url(base: &str, query: &str, page: i32) -> String {
    format!("{base}/search?q={}&page={page}", encode_query(query))
}

#[must_use]
pub(crate) fn chapter_list_url(base: &str, manga_url: &str, page: i32) -> String {
    format!("{base}/comics/{manga_url}/chapters?sort=latest&page={page}")
}

#[must_use]
pub(crate) fn manga_url(base: &str, manga_url: &str) -> String {
    format!("{base}/comics/{manga_url}")
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    parse_selector(css)
}

fn second_path_segment(
    base: &Url,
    element: scraper::ElementRef<'_>,
) -> Result<String, SourceError> {
    let joined = abs_url(base, element, "href");
    let url = Url::parse(&joined).map_err(|error| SourceError::Other(error.to_string()))?;
    url.path_segments()
        .and_then(|mut segments| segments.nth(1))
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other("missing comic id".to_owned()))
}

pub(crate) fn parse_comic_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let link_sel = selector("a.comic-link[href*=\"/comics/\"]:not([data-cover-ad])")?;
    let title_sel = selector("h3")?;
    let image_sel = selector("img.cover-image")?;
    let next_sel = selector("nav[data-site-pagination] a[aria-label=\"다음 페이지\"]")?;
    let mut mangas = Vec::new();
    for element in doc.select(&link_sel) {
        let title = element
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
        mangas.push(SManga {
            url: second_path_segment(base, element)?,
            title: Some(jsoup_text(title)),
            thumbnail_url: element
                .select(&image_sel)
                .next()
                .map(|image| abs_url(base, image, "src")),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

fn strong_with_own_text(doc: &Html, needle: &str) -> bool {
    selector("strong").is_ok_and(|selection| {
        doc.select(&selection)
            .any(|element| own_text(element).contains(needle))
    })
}

pub(crate) fn parse_manga_details(
    doc: &Html,
    manga: &SManga,
    base: &Url,
) -> Result<SManga, SourceError> {
    let info_sel = selector("section[aria-labelledby=\"comic-title\"]")?;
    let title_sel = selector("#comic-title")?;
    let cover_sel = selector("img[alt$=\"표지\"]")?;
    let author_sel = selector("#comic-title + p a")?;
    let description_sel = selector("[data-comic-description]")?;
    let genre_sel = selector("a[href*=\"/comics?category=\"]")?;

    let info = doc
        .select(&info_sel)
        .next()
        .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
    let title = info
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
    let author = info
        .select(&author_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let genre = info
        .select(&genre_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let status = if strong_with_own_text(doc, "완결") {
        2
    } else if strong_with_own_text(doc, "연재중") {
        1
    } else if strong_with_own_text(doc, "휴재") {
        6
    } else {
        0
    };
    let _ = base;
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(jsoup_text(title)),
        thumbnail_url: info
            .select(&cover_sel)
            .next()
            .map(|cover| abs_url(base, cover, "src")),
        author: (!author.is_empty()).then_some(author),
        description: info
            .select(&description_sel)
            .next()
            .map(|description| whole_text(description).trim().to_owned()),
        genre: (!genre.is_empty()).then_some(genre),
        status,
        ..SManga::default()
    })
}

pub(crate) fn parse_page_list(
    doc: &Html,
    base: &Url,
) -> Result<Vec<ext_common::api::Page>, SourceError> {
    let image_sel = selector("[data-reader-canvas] [data-reader-page] img[data-reader-image]")?;
    Ok(doc
        .select(&image_sel)
        .enumerate()
        .map(|(index, image)| ext_common::api::Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, image, "src")),
            music_key: None,
        })
        .collect())
}

#[must_use]
pub(crate) fn parse_chapter_date(raw: Option<&str>) -> i64 {
    let Some(expression) = DATE_RE.as_ref() else {
        return 0;
    };
    let Some(captures) = raw.and_then(|raw| expression.captures(raw)) else {
        return 0;
    };
    let number = |index: usize| {
        captures
            .get(index)
            .and_then(|m| m.as_str().parse::<u32>().ok())
    };
    let (Some(year), Some(month), Some(day)) = (number(1), number(2), number(3)) else {
        return 0;
    };
    let Some(date) = NaiveDate::from_ymd_opt(i32::try_from(year).unwrap_or(0), month, day) else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Seoul
        .from_local_datetime(&midnight)
        .earliest()
        .map_or(0, |datetime| datetime.timestamp_millis())
}

#[must_use]
pub(crate) fn to_schapter(manga_id: &str, id: i64, title: &str, date: Option<&str>) -> SChapter {
    SChapter {
        url: format!("/comics/{manga_id}/chapters/{id}"),
        name: title.to_owned(),
        date_upload: parse_chapter_date(date),
        ..SChapter::default()
    }
}

#[must_use]
pub(crate) fn sanitize_base_url(input: &str, default: &str) -> String {
    if input.trim().is_empty() {
        return default.to_owned();
    }
    let Ok(url) = Url::parse(input) else {
        return default.to_owned();
    };
    let scheme = url.scheme();
    let Some(host) = url.host_str() else {
        return default.to_owned();
    };
    let default_port = if scheme == "https" { 443 } else { 80 };
    let port = url.port();
    match port.filter(|port| *port != default_port) {
        Some(port) => format!("{scheme}://{host}:{port}"),
        None => format!("{scheme}://{host}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comic_and_search_urls_follow_the_kotlin_order() {
        assert_eq!(
            comics_url("https://newxtoon5.com", "popular", 1),
            "https://newxtoon5.com/comics?sort=popular&page=1"
        );
        assert_eq!(
            search_url("https://newxtoon5.com", "love", 2),
            "https://newxtoon5.com/search?q=love&page=2"
        );
        assert_eq!(
            filtered_comics_url("https://newxtoon5.com", &[("status", "완결")], 1),
            "https://newxtoon5.com/comics?status=%EC%99%84%EA%B2%B0&page=1"
        );
        assert_eq!(
            chapter_list_url("https://newxtoon5.com", "8067", 3),
            "https://newxtoon5.com/comics/8067/chapters?sort=latest&page=3"
        );
        assert_eq!(
            manga_url("https://newxtoon5.com", "8067"),
            "https://newxtoon5.com/comics/8067"
        );
    }

    #[test]
    fn filter_states_map_to_uri_parts() {
        assert_eq!(filter_value(&SORTS, Some(1)), Some("latest"));
        assert_eq!(filter_value(&CATEGORIES, None), None);
        assert_eq!(filter_value(&CATEGORIES, Some(3)), Some("성인"));
        assert_eq!(filter_value(&GENRES, Some(20)), Some("3266"));
        assert_eq!(filter_value(&WEEKDAYS, Some(8)), None);
    }

    #[test]
    fn chapter_dates_are_seoul_midnights() {
        assert_eq!(parse_chapter_date(Some("2026.09.10")), 1_788_966_000_000);
        assert_eq!(parse_chapter_date(Some("2026-09-10")), 0);
        assert_eq!(parse_chapter_date(None), 0);
    }

    #[test]
    fn base_urls_are_sanitized_like_the_preference() {
        assert_eq!(
            sanitize_base_url("https://newxtoon6.com/", DEFAULT_BASE_URL),
            "https://newxtoon6.com"
        );
        assert_eq!(sanitize_base_url("", DEFAULT_BASE_URL), DEFAULT_BASE_URL);
        assert_eq!(
            sanitize_base_url("nonsense", DEFAULT_BASE_URL),
            DEFAULT_BASE_URL
        );
        assert_eq!(
            sanitize_base_url("http://example.com:8080/x", DEFAULT_BASE_URL),
            "http://example.com:8080"
        );
    }

    #[test]
    fn comic_cards_skip_cover_ads() {
        let html = r#"<a class="comic-link" href="/comics/8067"><h3>One</h3><img class="cover-image" src="https://img/1.jpg"></a>
            <a class="comic-link" data-cover-ad href="/comics/999"><h3>Ad</h3></a>
            <nav data-site-pagination><a aria-label="다음 페이지" href="?page=2">2</a></nav>"#;
        let doc = Html::parse_document(html);
        let base = Url::parse("https://newxtoon5.com/comics?sort=popular&page=1").expect("url");
        let page = parse_comic_list(&doc, &base).unwrap_or_default();
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(page.mangas.first().unwrap().url, "8067");
        assert!(page.has_next_page);
    }
}
