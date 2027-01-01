use std::fmt::Write as _;
use std::sync::LazyLock;

use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{Filter, MangasPage, SChapter, SManga, SourceError};
use regex::Regex;
use scraper::Html;
use url::Url;

use crate::html::{abs_url, encoded_path, jsoup_text, own_text, parse_selector};

pub(crate) const MIRRORS: &[(&str, &str); 3] = &[
    ("ikanmh.xyz", "https://ikanmh.xyz"),
    ("ikanmh.cc", "https://ikanmh.cc"),
    ("www.jjmhw12.top", "https://www.jjmhw12.top"),
];
pub(crate) const MIRROR_TITLE: &str = "镜像站点";
pub(crate) const PREFERRED_MIRROR: &str = "preferred_mirror";

pub(crate) const TAGS: &[&str; 23] = &[
    "全部", "青春", "性感", "长腿", "多人", "御姐", "巨乳", "新婚", "媳妇", "暧昧", "清纯", "调教",
    "少妇", "风骚", "同居", "淫乱", "好友", "女神", "诱惑", "偷情", "出轨", "正妹", "家教",
];

pub(crate) const AREAS: &[(&str, &str); 4] =
    &[("全部", "-1"), ("韩国", "1"), ("日本", "2"), ("台湾", "3")];

pub(crate) const ENDS: &[(&str, &str); 3] = &[("全部", "-1"), ("连载中", "0"), ("已完结", "1")];

static CHAPTER_NUMBER: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"第([0-9]+)").ok());
static DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([0-9]{4})-([0-9]{2})-([0-9]{2})$").ok());

pub(crate) fn build_filters() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "分类".to_owned(),
            values: TAGS.iter().map(|tag| (*tag).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "地区".to_owned(),
            values: AREAS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "进度".to_owned(),
            values: ENDS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
    ]
}

#[must_use]
pub(crate) fn tag_value(state: Option<i32>) -> &'static str {
    let index = state
        .and_then(|value| usize::try_from(value).ok())
        .filter(|index| *index < TAGS.len())
        .unwrap_or(0);
    TAGS.get(index).unwrap_or(&TAGS[0])
}

#[must_use]
pub(crate) fn area_value(state: Option<i32>) -> &'static str {
    let index = state
        .and_then(|value| usize::try_from(value).ok())
        .filter(|index| *index < AREAS.len())
        .unwrap_or(0);
    AREAS.get(index).unwrap_or(&AREAS[0]).1
}

#[must_use]
pub(crate) fn end_value(state: Option<i32>) -> &'static str {
    let index = state
        .and_then(|value| usize::try_from(value).ok())
        .filter(|index| *index < ENDS.len())
        .unwrap_or(0);
    ENDS.get(index).unwrap_or(&ENDS[0]).1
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
pub(crate) fn booklist_url(base: &str, page: i32, tag: &str, area: &str, end: &str) -> String {
    let mut url = format!(
        "{base}/booklist/?tag={}&area={}&end={}",
        encode_query(tag),
        encode_query(area),
        encode_query(end)
    );
    if page > 1 {
        let _formatted = write!(url, "&page={page}");
    }
    url
}

#[must_use]
pub(crate) fn update_url(base: &str, page: i32) -> String {
    if page > 1 {
        format!("{base}/update?page={page}")
    } else {
        format!("{base}/update")
    }
}

#[must_use]
pub(crate) fn search_url(base: &str, query: &str) -> String {
    format!("{base}/search?keyword={}", encode_query(query))
}

fn absolute_path(base: &Url, element: scraper::ElementRef<'_>) -> Result<String, SourceError> {
    let joined = abs_url(base, element, "href");
    Url::parse(&joined)
        .map(|url| encoded_path(&url))
        .map_err(|error| SourceError::Other(error.to_string()))
}

fn attr_non_empty(element: Option<scraper::ElementRef<'_>>, attr: &str) -> Option<String> {
    element
        .and_then(|element| element.attr(attr))
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub(crate) fn parse_list_cards(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let item_sel = parse_selector("ul.manga-list-2 > li")?;
    let link_sel = parse_selector(".manga-list-2-title a[href]")?;
    let any_link_sel = parse_selector("a[href]")?;
    let title_sel = parse_selector(".manga-list-2-title")?;
    let image_sel = parse_selector("img[data-original]")?;
    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let link = item
            .select(&link_sel)
            .next()
            .or_else(|| item.select(&any_link_sel).next());
        let Some(link) = link else {
            continue;
        };
        let mut title = jsoup_text(link);
        if title.is_empty() {
            title = item
                .select(&title_sel)
                .next()
                .map_or_else(String::new, jsoup_text);
        }
        if title.is_empty() {
            continue;
        }
        mangas.push(SManga {
            url: absolute_path(base, link)?,
            title: Some(title),
            thumbnail_url: attr_non_empty(item.select(&image_sel).next(), "data-original"),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

pub(crate) fn parse_search_cards(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let item_sel = parse_selector("ul.book-list > li")?;
    let link_sel = parse_selector("a[href]")?;
    let title_sel = parse_selector("p.book-list-info-title")?;
    let image_sel = parse_selector("img.book-list-cover-img")?;
    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let Some(link) = item.select(&link_sel).next() else {
            continue;
        };
        let title = item
            .select(&title_sel)
            .next()
            .map_or_else(String::new, jsoup_text);
        if title.is_empty() {
            continue;
        }
        mangas.push(SManga {
            url: absolute_path(base, link)?,
            title: Some(title),
            thumbnail_url: attr_non_empty(item.select(&image_sel).next(), "data-original"),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

pub(crate) fn has_next_page(doc: &Html) -> bool {
    parse_selector("div.pagination a.paginate-btn[title=\"下一页\"]")
        .is_ok_and(|selector| doc.select(&selector).next().is_some())
}

#[must_use]
pub(crate) fn list_page(mangas: Vec<SManga>, has_next: bool) -> MangasPage {
    MangasPage {
        mangas,
        has_next_page: has_next,
    }
}

pub(crate) fn parse_details(doc: &Html, manga: &SManga) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("p.detail-main-info-title")?;
    let cover_sel = parse_selector(".detail-main-cover img")?;
    let description_sel = parse_selector("p.detail-desc")?;
    let genre_sel = parse_selector("p.detail-main-info-class a")?;
    let author_sel = parse_selector("p.detail-main-info-author")?;
    let author_link_sel = parse_selector("a")?;
    let status_sel = parse_selector("span.detail-list-title-1")?;

    let mut result = manga.clone();
    if let Some(title) = doc.select(&title_sel).next() {
        result.title = Some(jsoup_text(title));
    }
    result.thumbnail_url = attr_non_empty(doc.select(&cover_sel).next(), "data-original");
    result.description = doc.select(&description_sel).next().map(jsoup_text);
    result.genre = Some(
        doc.select(&genre_sel)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", "),
    );
    result.author = doc
        .select(&author_sel)
        .find(|author| own_text(*author).starts_with("作者"))
        .and_then(|author| author.select(&author_link_sel).next())
        .map(jsoup_text);
    result.status = match doc.select(&status_sel).next().map(jsoup_text).as_deref() {
        Some("连载中") => 1,
        Some("已完结") => 2,
        _ => 0,
    };
    Ok(result)
}

pub(crate) fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let date_sel = parse_selector("span.detail-list-title-3")?;
    let chapter_sel = parse_selector("ul#detail-list-select a.chapteritem")?;
    let updated_date = doc
        .select(&date_sel)
        .next()
        .map(jsoup_text)
        .map(|text| {
            text.strip_suffix("更新")
                .map_or_else(|| text.clone(), str::to_owned)
        })
        .map_or(0, |text| parse_date(&text));

    let mut chapters: Vec<SChapter> = doc
        .select(&chapter_sel)
        .map(|element| {
            let name = jsoup_text(element);
            let number = CHAPTER_NUMBER
                .as_ref()
                .and_then(|regex| regex.captures(&name))
                .and_then(|captures| captures.get(1))
                .and_then(|matched| matched.as_str().parse::<f32>().ok());
            Ok(SChapter {
                url: absolute_path(base, element)?,
                name,
                chapter_number: number.unwrap_or(0.0),
                ..SChapter::default()
            })
        })
        .collect::<Result<Vec<_>, SourceError>>()?;
    chapters.reverse();
    if let Some(first) = chapters.first_mut() {
        first.date_upload = updated_date;
    }
    Ok(chapters)
}

pub(crate) fn parse_page_list(doc: &Html) -> Result<Vec<ext_common::api::Page>, SourceError> {
    let image_sel = parse_selector("#cp_img img[data-original]")?;
    Ok(doc
        .select(&image_sel)
        .enumerate()
        .map(|(index, image)| ext_common::api::Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: image.attr("data-original").map(str::to_owned),
            music_key: None,
        })
        .collect())
}

#[must_use]
pub(crate) fn parse_date(raw: &str) -> i64 {
    let Some(regex) = DATE_RE.as_ref() else {
        return 0;
    };
    let Some(captures) = regex.captures(raw) else {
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
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .map_or(0, |datetime| datetime.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use scraper::Html;

    use super::*;

    #[test]
    fn booklist_urls_follow_the_page_and_filters() {
        assert_eq!(
            booklist_url("https://ikanmh.xyz", 1, "全部", "-1", "-1"),
            "https://ikanmh.xyz/booklist/?tag=%E5%85%A8%E9%83%A8&area=-1&end=-1"
        );
        assert_eq!(
            booklist_url("https://ikanmh.xyz", 2, "少妇", "1", "0"),
            "https://ikanmh.xyz/booklist/?tag=%E5%B0%91%E5%A6%87&area=1&end=0&page=2"
        );
        assert_eq!(
            update_url("https://ikanmh.xyz", 1),
            "https://ikanmh.xyz/update"
        );
        assert_eq!(
            update_url("https://ikanmh.xyz", 3),
            "https://ikanmh.xyz/update?page=3"
        );
        assert_eq!(
            search_url("https://ikanmh.xyz", "love"),
            "https://ikanmh.xyz/search?keyword=love"
        );
    }

    #[test]
    fn filter_states_map_to_site_values() {
        assert_eq!(tag_value(Some(1)), "青春");
        assert_eq!(tag_value(Some(22)), "家教");
        assert_eq!(tag_value(Some(23)), "全部");
        assert_eq!(area_value(Some(2)), "2");
        assert_eq!(end_value(Some(1)), "0");
    }

    #[test]
    fn list_dates_are_midnight_of_the_system_zone() {
        assert_eq!(parse_date("2026-12-05"), 1_796_403_600_000);
        assert_eq!(parse_date("2026-13-05"), 0);
        assert_eq!(parse_date(""), 0);
    }

    #[test]
    fn cards_keep_the_path_and_the_thumbnail() {
        let html = r#"<ul class="manga-list-2"><li>
            <a href="/book/1272"><img data-original="https://cdn/cover.jpg"></a>
            <h4 class="manga-list-2-title"><a href="/book/1272">女友的美魔女媽媽</a></h4>
            </li></ul>"#;
        let doc = Html::parse_document(html);
        let base = Url::parse("https://ikanmh.xyz/booklist/").expect("url");
        let mangas = parse_list_cards(&doc, &base).unwrap_or_default();
        assert_eq!(mangas.len(), 1);
        assert_eq!(mangas.first().unwrap().url, "/book/1272");
        assert_eq!(
            mangas.first().unwrap().title.as_deref(),
            Some("女友的美魔女媽媽")
        );
        assert_eq!(
            mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://cdn/cover.jpg")
        );
    }

    #[test]
    fn chapters_are_reversed_and_only_the_newest_gets_the_date() {
        let html = r#"<div class="detail-list-title"><span class="detail-list-title-3">2026-12-05更新</span></div>
            <ul id="detail-list-select">
              <li><a href="/chapter/59787" class="chapteritem">第1話</a></li>
              <li><a href="/chapter/59788" class="chapteritem">第2話</a></li>
            </ul>"#;
        let doc = Html::parse_document(html);
        let base = Url::parse("https://ikanmh.xyz/book/1272").expect("url");
        let chapters = parse_chapters(&doc, &base).unwrap_or_default();
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters.first().unwrap().url, "/chapter/59788");
        assert_eq!(chapters.first().unwrap().chapter_number, 2.0);
        assert_eq!(chapters.first().unwrap().date_upload, 1_796_403_600_000);
        assert_eq!(chapters.get(1).unwrap().date_upload, 0);
    }
}
