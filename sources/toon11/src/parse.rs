use std::fmt::Write as _;
use std::sync::LazyLock;

use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{Filter, MangasPage, SChapter, SManga, SourceError, UpdateStrategy};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde_json::Map;
use url::Url;

use crate::html::{abs_url, jsoup_text, next_span_after_label, own_text, parse_selector, raw_text};

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("인기만화", "/bbs/board.php?bo_table=toon_c"),
    (
        "최신만화",
        "/bbs/board.php?bo_table=toon_c&tablename=최신만화&type=upd",
    ),
];

pub(crate) const STATUSES: &[(&str, &str)] = &[("전체", "0"), ("완결", "1")];

pub(crate) const GENRES: &[(&str, &str)] = &[
    ("전체", ""),
    ("SF", "SF"),
    ("무협", "무협"),
    ("TS", "TS"),
    ("개그", "개그"),
    ("드라마", "드라마"),
    ("러브코미디", "러브코미디"),
    ("먹방", "먹방"),
    ("백합", "백합"),
    ("붕탁", "붕탁"),
    ("스릴러", "스릴러"),
    ("스포츠", "스포츠"),
    ("시대", "시대"),
    ("액션", "액션"),
    ("순정", "순정"),
    ("일상+치유", "일상%2B치유"),
    ("추리", "추리"),
    ("판타지", "판타지"),
    ("학원", "학원"),
    ("호러", "호러"),
    ("BL", "BL"),
    ("17", "17"),
    ("이세계", "이세계"),
    ("전생", "전생"),
    ("라노벨", "라노벨"),
    ("애니화", "애니화"),
    ("TL", "TL"),
];

static DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([0-9]{2})\.([0-9]{2})\.([0-9]{2})$").ok());

static IMG_LIST_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?s)img_list\s*=\s*(\[.*?])").ok());

static IMG_LIST_2_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?s)img_list_2\s*=\s*(\[.*?])").ok());

pub(crate) fn build_filters() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Note: can't combine search query with filters, status filter only has effect in 인기만화"
                .to_owned(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Select {
            name: "Sort".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: STATUSES.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "Genre".to_owned(),
            values: GENRES.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
    ]
}

fn select_option<'a>(options: &'a [(&str, &str)], index: Option<i32>) -> &'a str {
    let index = index
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0);
    options
        .get(index)
        .or_else(|| options.first())
        .map_or("", |(_, value)| *value)
}

pub(crate) fn sort_path(index: Option<i32>) -> &'static str {
    select_option(SORTS, index)
}

pub(crate) fn status_value(index: Option<i32>) -> &'static str {
    select_option(STATUSES, index)
}

pub(crate) fn genre_value(index: Option<i32>) -> &'static str {
    select_option(GENRES, index)
}

#[must_use]
pub(crate) fn manga_url(title: &str, id: &str) -> String {
    format!("/bbs/board.php?bo_table=toons&stx={title}&is={id}")
}

fn encode_query(raw: &str) -> String {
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
pub(crate) fn search_by_query_url(query: &str) -> String {
    format!(
        "https://www.11toon.com/bbs/search_stx.php?stx={}",
        encode_query(query)
    )
}

#[must_use]
pub(crate) fn search_by_filters_url(
    page: i32,
    sort: Option<i32>,
    status: Option<i32>,
    genre: Option<i32>,
) -> String {
    let path = sort_path(sort);
    let mut url = format!("https://www.11toon.com{}", encode_uri(path));
    url.push(if path.contains('?') { '&' } else { '?' });
    let _formatted = write!(url, "is_over={}", encode_query(status_value(status)));
    if page > 1 {
        let _formatted = write!(url, "&page={page}");
    }
    let genre = genre_value(genre);
    if !genre.is_empty() {
        let _formatted = write!(url, "&sca={}", encode_query(genre));
    }
    url
}

#[must_use]
pub(crate) fn encode_uri(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if !(0x21..0x7F).contains(&byte)
            || matches!(
                byte,
                b'"' | b'<' | b'>' | b'`' | b'{' | b'}' | b'|' | b'\\' | b'^' | b'[' | b']'
            )
        {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

pub(crate) fn parse_manga_list(
    doc: &Html,
    base: &Url,
    thumbnail_from_style: bool,
) -> Result<MangasPage, SourceError> {
    let item_sel = parse_selector("li[data-id]")?;
    let title_sel = parse_selector(".homelist-title")?;
    let thumb_sel = parse_selector(".homelist-thumb")?;
    let end_sel = parse_selector(".pg_end")?;
    let mut mangas = Vec::new();
    for element in doc.select(&item_sel) {
        let title = element
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
        let title = jsoup_text(title);
        let thumbnail_url = element.select(&thumb_sel).next().map(|thumb| {
            if thumbnail_from_style {
                format!(
                    "https:{}",
                    style_image_url(thumb.attr("style").unwrap_or_default())
                )
            } else {
                abs_url(base, thumb, "data-mobile-image")
            }
        });
        mangas.push(SManga {
            url: manga_url(&title, element.attr("data-id").unwrap_or_default()),
            title: Some(title),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&end_sel).next().is_some(),
    })
}

fn style_image_url(style: &str) -> String {
    let after = style.split_once("url('").map_or(style, |(_, rest)| rest);
    after
        .split_once("')")
        .map_or(after, |(before, _)| before)
        .to_owned()
}

pub(crate) fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("h2.title")?;
    let banner_sel = parse_selector("img.banner")?;
    let title = doc
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
    let mut manga = SManga {
        title: Some(jsoup_text(title)),
        ..SManga::default()
    };
    manga.thumbnail_url = doc
        .select(&banner_sel)
        .next()
        .map(|banner| abs_url(base, banner, "src"));
    if let Some(status) = next_span_after_label(doc, "분류") {
        manga.status = parse_status(&status);
    }
    if let Some(author) = next_span_after_label(doc, "작가") {
        manga.author = Some(author);
    }
    if let Some(description) = next_span_after_label(doc, "소개") {
        manga.description = Some(description);
    }
    if let Some(genre) = next_span_after_label(doc, "장르") {
        manga.genre = Some(
            genre
                .split(',')
                .map(str::trim)
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    manga.update_strategy = UpdateStrategy::AlwaysUpdate;
    Ok(manga)
}

fn parse_status(text: &str) -> i32 {
    if text.contains("완결") {
        return 2;
    }
    let ongoing = ["주간", "월간", "연재", "격주"]
        .iter()
        .any(|word| text.contains(word));
    i32::from(u8::from(ongoing))
}

pub(crate) fn collect_chapters(doc: &Html, chapters: &mut Vec<SChapter>) {
    let Ok(list_sel) = parse_selector("#comic-episode-list > li") else {
        return;
    };
    for element in doc.select(&list_sel) {
        chapters.push(parse_chapter(element));
    }
}

pub(crate) fn has_pagination(doc: &Html) -> bool {
    parse_selector("span.pg").is_ok_and(|selector| doc.select(&selector).next().is_some())
}

pub(crate) fn next_page_url(doc: &Html, base: &Url) -> Option<String> {
    let selector = parse_selector(".pg_current ~ .pg_page").ok()?;
    let link = doc.select(&selector).next()?;
    let url = abs_url(base, link, "href");
    (!url.trim().is_empty()).then_some(url)
}

pub(crate) fn parse_chapter(element: ElementRef<'_>) -> SChapter {
    let mut chapter = SChapter::default();
    let Ok(button_sel) = parse_selector("button") else {
        return chapter;
    };
    let Ok(date_sel) = parse_selector(".free-date") else {
        return chapter;
    };
    let Ok(title_sel) = parse_selector(".episode-title") else {
        return chapter;
    };
    if let Some(button) = element.select(&button_sel).next() {
        let onclick = button.attr("onclick").unwrap_or_default();
        chapter.url = substring_between(onclick, "location.href='.", "'");
        if let Some(title) = button.select(&title_sel).next() {
            chapter.name = jsoup_text(title);
        }
    }
    if let Some(date) = element.select(&date_sel).next() {
        chapter.date_upload = parse_date(&own_text(date));
    }
    chapter
}

fn substring_between(raw: &str, after: &str, before: &str) -> String {
    let rest = raw.split_once(after).map_or(raw, |(_, rest)| rest);
    rest.split_once(before)
        .map_or(rest, |(head, _)| head)
        .to_owned()
}

#[must_use]
pub(crate) fn parse_date(raw: &str) -> i64 {
    let Some(re) = DATE_RE.as_ref() else {
        return 0;
    };
    let Some(caps) = re.captures(raw) else {
        return 0;
    };
    let number = |index: usize| caps.get(index).and_then(|m| m.as_str().parse::<u32>().ok());
    let (Some(year), Some(month), Some(day)) = (number(1), number(2), number(3)) else {
        return 0;
    };
    let Some(date) = NaiveDate::from_ymd_opt(2000 + i32::try_from(year).unwrap_or(0), month, day)
    else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .map_or(0, |dt| dt.timestamp_millis())
}

pub(crate) fn extract_image_list(
    regex: Option<&Regex>,
    script: &str,
) -> Result<Vec<String>, SourceError> {
    let Some(re) = regex else {
        return Ok(Vec::new());
    };
    let Some(caps) = re.captures(script) else {
        return Ok(Vec::new());
    };
    let Some(list) = caps.get(1) else {
        return Ok(Vec::new());
    };
    serde_json::from_str(list.as_str()).map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn image_lists() -> (Option<&'static Regex>, Option<&'static Regex>) {
    (IMG_LIST_RE.as_ref(), IMG_LIST_2_RE.as_ref())
}

pub(crate) fn find_script(doc: &Html, needle: &str) -> Option<String> {
    let selector = parse_selector("script").ok()?;
    doc.select(&selector)
        .find(|script| {
            raw_text(*script)
                .to_lowercase()
                .contains(&needle.to_lowercase())
        })
        .map(raw_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_reduced_year_start_of_day() {
        let parsed = parse_date("26.12.01");
        let expected = Local
            .with_ymd_and_hms(2026, 12, 1, 0, 0, 0)
            .earliest()
            .map(|dt| dt.timestamp_millis());
        assert_eq!(Some(parsed), expected);
        assert_eq!(parse_date("22.07.01") % 86_400_000, parsed % 86_400_000);
        assert_eq!(parse_date(""), 0);
        assert_eq!(parse_date("22.07.01(1)"), 0);
    }

    #[test]
    fn search_urls_follow_the_filters() {
        assert_eq!(
            search_by_query_url("love"),
            "https://www.11toon.com/bbs/search_stx.php?stx=love"
        );
        assert_eq!(
            search_by_query_url("a b"),
            "https://www.11toon.com/bbs/search_stx.php?stx=a%20b"
        );
        assert_eq!(
            search_by_filters_url(1, Some(1), Some(0), Some(0)),
            "https://www.11toon.com/bbs/board.php?bo_table=toon_c&tablename=%EC%B5%9C%EC%8B%A0%EB%A7%8C%ED%99%94&type=upd&is_over=0"
        );
        assert_eq!(
            search_by_filters_url(2, None, Some(1), Some(2)),
            "https://www.11toon.com/bbs/board.php?bo_table=toon_c&is_over=1&page=2&sca=%EB%AC%B4%ED%98%91"
        );
    }

    #[test]
    fn requests_encode_korean_titles() {
        assert_eq!(
            encode_uri("https://www.11toon.com/bbs/board.php?bo_table=toons&stx=열혈강호&is=1"),
            "https://www.11toon.com/bbs/board.php?bo_table=toons&stx=%EC%97%B4%ED%98%88%EA%B0%95%ED%98%B8&is=1"
        );
        assert_eq!(
            manga_url("열혈강호", "1"),
            "/bbs/board.php?bo_table=toons&stx=열혈강호&is=1"
        );
    }

    #[test]
    fn chapter_urls_come_from_the_onclick_attribute() {
        assert_eq!(
            substring_between(
                "location.href='./board.php?bo_table=toons&wr_id=1835187&stx=열혈강호&is=1'",
                "location.href='.",
                "'"
            ),
            "/board.php?bo_table=toons&wr_id=1835187&stx=열혈강호&is=1"
        );
    }

    #[test]
    fn style_thumbnails_use_the_background_image() {
        assert_eq!(
            style_image_url("background-image: url('//11toon8.com/data/toon_category/1.webp');"),
            "//11toon8.com/data/toon_category/1.webp"
        );
        assert_eq!(style_image_url("color: red"), "color: red");
    }
}
