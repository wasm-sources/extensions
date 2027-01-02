use std::collections::HashSet;
use std::sync::LazyLock;

use ext_common::api::MangaStats;
use ext_common::api::{MangasPage, SChapter, SManga, SourceError};
use ext_common::metadata::{comic_type_language, rating_from_scale};
use regex::Regex;
use scraper::{ElementRef, Html, Node};
use serde::Deserialize;
use url::Url;

use crate::date::{parse_chapter_date, parse_medam_chapter_date};
use crate::html::{
    abs_url, cover_url, jsoup_text, own_text, parse_selector, strip_domain, text_or_none,
    to_cover_url,
};
use crate::markdown::{is_placeholder, parse_description};

static CHAPTER_NAME_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)chap\s*[0-9]+(?:\.[0-9]+)?").ok());
static CHAPTER_WORD_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?i)chap").ok());
static MULTI_SPACE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s+").ok());
static MEDAM_CHAPTER_NAME_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)chap\s*[0-9]+(?:[.,][0-9]+)?(?:\s*:\s*.+)?").ok());
static MEDAM_CHAPTER_NUM_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[0-9]+(?:[.,][0-9]+)?").ok());

#[derive(Clone, Debug)]
pub(crate) struct FilterOption {
    pub name: String,
    pub path: String,
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    data: Vec<SearchResultDto>,
}

#[derive(Deserialize)]
struct SearchResultDto {
    title: String,
    link: String,
    #[serde(default)]
    img: Option<serde_json::Value>,
}

pub(crate) fn parse_popular(
    doc: &Html,
    base: &Url,
    manga_path: &str,
) -> Result<MangasPage, SourceError> {
    let sel = parse_selector("ul.most-views.single-list-comic li.position-relative")?;
    let mangas = doc
        .select(&sel)
        .filter_map(|el| manga_from_list_item(el, base, manga_path).ok().flatten())
        .collect();
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

pub(crate) fn parse_manga_list(
    doc: &Html,
    base: &Url,
    manga_path: &str,
) -> Result<MangasPage, SourceError> {
    let primary = parse_selector("#archive-list-table li.position-relative")?;
    let mut items: Vec<ElementRef<'_>> = doc.select(&primary).collect();
    if items.is_empty() {
        let fallback = parse_selector("ul.single-list-comic li.position-relative")?;
        items = doc.select(&fallback).collect();
    }
    if items.is_empty() {
        return parse_manga_grid(doc, base, manga_path);
    }
    let mangas = items
        .into_iter()
        .filter_map(|el| manga_from_list_item(el, base, manga_path).ok().flatten())
        .collect();
    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(doc)?,
    })
}

pub(crate) fn parse_manga_grid(
    doc: &Html,
    base: &Url,
    manga_path: &str,
) -> Result<MangasPage, SourceError> {
    let sel = parse_selector(".col-md-3.col-xs-6.comic-item")?;
    let mangas = doc
        .select(&sel)
        .filter_map(|el| manga_from_grid_item(el, base, manga_path).ok().flatten())
        .collect();
    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(doc)?,
    })
}

pub(crate) fn parse_search_json(body: &str, manga_path: &str) -> Result<MangasPage, SourceError> {
    let parsed: SearchResponse = serde_json::from_str(body)
        .map_err(|error| SourceError::Other(format!("invalid search json: {error}")))?;
    let needle = format!("/{manga_path}/");
    let mut seen = HashSet::new();
    let mut mangas = Vec::new();
    for item in parsed.data {
        if !item.link.contains(&needle) {
            continue;
        }
        let url = strip_domain(&item.link);
        if !seen.insert(url.clone()) {
            continue;
        }
        let thumbnail_url = item
            .img
            .as_ref()
            .and_then(serde_json::Value::as_str)
            .map(to_cover_url);
        mangas.push(SManga {
            url,
            title: Some(item.title),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn manga_from_list_item(
    el: ElementRef<'_>,
    base: &Url,
    manga_path: &str,
) -> Result<Option<SManga>, SourceError> {
    let link_sel = parse_selector(&format!("p.super-title a[href*=\"/{manga_path}/\"]"))?;
    let Some(link) = el.select(&link_sel).next() else {
        return Ok(None);
    };
    let img_sel = parse_selector("img.list-left-img")?;
    let thumbnail_url = el
        .select(&img_sel)
        .next()
        .and_then(|img| cover_url(img, base));
    Ok(Some(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(jsoup_text(link)),
        thumbnail_url,
        ..SManga::default()
    }))
}

fn manga_from_grid_item(
    el: ElementRef<'_>,
    base: &Url,
    manga_path: &str,
) -> Result<Option<SManga>, SourceError> {
    let link_sel = parse_selector(&format!("a[href*=\"/{manga_path}/\"]"))?;
    let Some(link) = el.select(&link_sel).next() else {
        return Ok(None);
    };
    let title_sel = parse_selector("h3.comic-title")?;
    let title = el
        .select(&title_sel)
        .next()
        .and_then(text_or_none)
        .or_else(|| {
            link.attr("title")
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
        });
    let Some(title) = title else {
        return Ok(None);
    };
    let img_sel = parse_selector("img")?;
    let thumbnail_url = el
        .select(&img_sel)
        .next()
        .and_then(|img| cover_url(img, base));
    Ok(Some(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    }))
}

fn has_next_page(doc: &Html) -> Result<bool, SourceError> {
    let sel = parse_selector("ul.pager li.next:not(.disabled) a")?;
    Ok(doc.select(&sel).next().is_some())
}

pub(crate) fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("h2.info-title")?;
    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing h2.info-title".to_owned()))?;

    let thumb_sel = parse_selector(".comic-intro img.img-thumbnail")?;
    let thumbnail_url = doc
        .select(&thumb_sel)
        .next()
        .and_then(|img| cover_url(img, base));

    let strong_sel = parse_selector("strong")?;
    let author = doc.select(&strong_sel).find_map(|strong| {
        if !jsoup_text(strong).to_lowercase().contains("tác giả") {
            return None;
        }
        let next = next_element_sibling(strong)?;
        if next.value().name() != "span" {
            return None;
        }
        let text = jsoup_text(next);
        (!is_placeholder(&text)).then_some(text)
    });

    let genre_sel = parse_selector(".comic-info .tags a[href*=\"/the-loai/\"]")?;
    let genres: Vec<String> = doc.select(&genre_sel).map(jsoup_text).collect();

    let status_sel = parse_selector("span.comic-stt")?;
    let status = parse_status(doc.select(&status_sel).next().map(jsoup_text).as_deref());

    let intro_sel = parse_selector(".intro-container")?;
    let description = parse_description(doc.select(&intro_sel).next(), base);
    let alt_titles = doc
        .select(&strong_sel)
        .find_map(|strong| {
            if !jsoup_text(strong).to_lowercase().contains("tên khác") {
                return None;
            }
            let next = next_element_sibling(strong)?;
            if next.value().name() != "span" {
                return None;
            }
            let text = jsoup_text(next);
            let trimmed = text.trim();
            (!is_placeholder(trimmed)
                && !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case(title.trim()))
            .then(|| trimmed.to_owned())
        })
        .into_iter()
        .collect();

    Ok(SManga {
        title: Some(title),
        thumbnail_url,
        author,
        genre: None,
        genres,
        status,
        description,
        alt_titles,
        ..SManga::default()
    })
}

pub(crate) fn parse_status(status: Option<&str>) -> i32 {
    let Some(raw) = status else {
        return 0;
    };
    let normalized = raw.to_lowercase();
    if normalized.contains("đang tiến hành") {
        1
    } else if normalized.contains("hoàn thành") || normalized.contains("trọn bộ") {
        2
    } else {
        0
    }
}

pub(crate) fn parse_chapters_page(
    doc: &Html,
    base: &Url,
) -> Result<(Vec<SChapter>, Option<String>), SourceError> {
    let row_sel = parse_selector(".chapter-table table tbody tr")?;
    let link_sel = parse_selector("a.text-capitalize[href]")?;
    let span_sel = parse_selector("span.hidden-sm.hidden-xs")?;
    let date_sel = parse_selector("td.hidden-xs.hidden-sm")?;
    let lock_sel = parse_selector(".glyphicon-lock, .fa-lock, .icon-lock")?;

    let mut chapters = Vec::new();
    for row in doc.select(&row_sel) {
        let Some(link) = row.select(&link_sel).next() else {
            continue;
        };
        let raw_name = link
            .select(&span_sel)
            .next()
            .map_or_else(|| jsoup_text(link), jsoup_text);
        let chapter_name = normalize_chapter_name(&raw_name);
        let name = if row.select(&lock_sel).next().is_some() {
            format!("🔒 {chapter_name}")
        } else {
            chapter_name
        };
        let date_text = row.select(&date_sel).next().map(jsoup_text);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            date_upload: parse_chapter_date(date_text.as_deref()),
            number: Some("nan".to_owned()),
            ..SChapter::default()
        });
    }

    let next_sel = parse_selector("ul.pager li.next:not(.disabled) a[href]:not([href=\"#\"])")?;
    let next_url = doc
        .select(&next_sel)
        .next()
        .map(|a| abs_url(base, a, "href"))
        .filter(|url| !url.is_empty());

    Ok((chapters, next_url))
}

pub(crate) fn normalize_chapter_name(raw_name: &str) -> String {
    if let Some(matched) = CHAPTER_NAME_RE.as_ref().and_then(|re| re.find(raw_name)) {
        let with_chap = CHAPTER_WORD_RE.as_ref().map_or_else(
            || matched.as_str().to_owned(),
            |re| re.replace_all(matched.as_str(), "Chap").into_owned(),
        );
        return MULTI_SPACE_RE.as_ref().map_or_else(
            || with_chap.clone(),
            |re| re.replace_all(&with_chap, " ").into_owned(),
        );
    }
    let after_en_dash = raw_name
        .rsplit_once('–')
        .map_or(raw_name, |(_, after)| after);
    let after_hyphen = after_en_dash
        .rsplit_once('-')
        .map_or(after_en_dash, |(_, after)| after)
        .trim();
    if after_hyphen.is_empty() {
        raw_name.to_owned()
    } else {
        after_hyphen.to_owned()
    }
}

pub(crate) fn parse_filter_tabs(
    doc: &Html,
    base: &Url,
    tabs: &[(String, String)],
) -> Result<Vec<Vec<FilterOption>>, SourceError> {
    let mut out = Vec::with_capacity(tabs.len());
    for (_, selector) in tabs {
        let sel = parse_selector(&format!("{selector} a[href]"))?;
        let mut seen = HashSet::new();
        let mut options = Vec::new();
        for link in doc.select(&sel) {
            let Some(name) = text_or_none(link) else {
                continue;
            };
            let href = abs_url(base, link, "href");
            let Ok(parsed) = Url::parse(&href) else {
                continue;
            };
            let path = parsed.path().to_owned();
            if seen.insert(path.clone()) {
                options.push(FilterOption { name, path });
            }
        }
        out.push(options);
    }
    Ok(out)
}

pub(crate) fn parse_medam_popular(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let sel = parse_selector("#day-charts .sidebar-comic-block")?;
    let mangas = dedup_mangas(
        doc.select(&sel)
            .filter_map(|el| medam_manga_from_block(el, base).ok().flatten()),
    );
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

pub(crate) fn parse_medam_filter_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let sel = parse_selector("div.comic-list-item")?;
    let mangas = dedup_mangas(
        doc.select(&sel)
            .filter_map(|el| medam_manga_from_block(el, base).ok().flatten()),
    );
    let pager_sel = parse_selector("a[href*=\"?trang=\"]")?;
    let has_next = doc
        .select(&pager_sel)
        .any(|el| jsoup_text(el).to_lowercase().contains("sau"));
    Ok(MangasPage {
        mangas,
        has_next_page: has_next,
    })
}

fn medam_manga_from_block(el: ElementRef<'_>, base: &Url) -> Result<Option<SManga>, SourceError> {
    let link_sel = parse_selector(
        "a.sidebar-comic-block-link[href*=\"/truyen/\"], a.comic-block-link[href*=\"/truyen/\"]",
    )?;
    let title_sel = parse_selector("h3.sidebar-comic-block-title, h3.comic-block-title")?;
    let Some(link) = el.select(&link_sel).next() else {
        return Ok(None);
    };
    let Some(heading) = el.select(&title_sel).next() else {
        return Ok(None);
    };
    let img_sel = parse_selector("img.koi-img, div.comic-block-img img")?;
    let thumbnail_url = el
        .select(&img_sel)
        .next()
        .and_then(|img| cover_url(img, base));
    Ok(Some(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(jsoup_text(heading)),
        thumbnail_url,
        ..SManga::default()
    }))
}

pub(crate) fn parse_medam_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("h2.comic-title")?;
    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing h2.comic-title".to_owned()))?;

    let meta_img_sel = parse_selector("div.comic-desc-list meta[itemprop=image]")?;
    let fallback_img_sel = parse_selector("div.comic-info-img img, div.chapter-item-img img")?;
    let thumbnail_url = doc
        .select(&meta_img_sel)
        .next()
        .map(|el| abs_url(base, el, "content"))
        .filter(|s| !s.is_empty())
        .map(|s| to_cover_url(&s))
        .or_else(|| {
            doc.select(&fallback_img_sel)
                .next()
                .and_then(|img| cover_url(img, base))
        });

    let info_sel = parse_selector("div.comic-desc-list ul.list-unstyled li")?;
    let strong_sel = parse_selector("strong")?;
    let author = doc.select(&info_sel).find_map(|row| {
        let has_label = row
            .select(&strong_sel)
            .next()
            .is_some_and(|s| jsoup_text(s).to_lowercase().contains("tác giả"));
        if !has_label {
            return None;
        }
        let val = own_text(row);
        (!is_placeholder(&val)).then_some(val)
    });

    let genre_sel = parse_selector("div.comic-desc-tags a[href*=\"/the-loai/\"]")?;
    let genres: Vec<String> = doc
        .select(&genre_sel)
        .map(|a| {
            let t = jsoup_text(a);
            t.strip_prefix('#').unwrap_or(&t).to_owned()
        })
        .collect();

    let status_sel = parse_selector("span.comic-stt")?;
    let status = parse_status(doc.select(&status_sel).next().map(jsoup_text).as_deref());

    let title_block_sel = parse_selector(".title-block")?;
    let h3_sel = parse_selector("h3")?;
    let synopsis = doc.select(&title_block_sel).find_map(|block| {
        let has_intro = block
            .select(&h3_sel)
            .any(|h3| own_text(h3).to_lowercase().contains("giới thiệu"));
        if !has_intro {
            return None;
        }
        next_element_sibling(block).filter(|sib| sib.value().name() == "div")
    });
    let description = parse_description(synopsis, base);

    Ok(SManga {
        title: Some(title),
        thumbnail_url,
        author,
        genre: None,
        genres,
        status,
        description,
        ..SManga::default()
    })
}

pub(crate) fn parse_medam_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = parse_selector("div.chapter-list div.chapter-item")?;
    let link_sel = parse_selector("a.chapter-link[href*=\"-chap-\"]")?;
    let title_sel = parse_selector("p.chapter-title")?;
    let meta_sel = parse_selector("p.chapter-meta")?;
    let lock_sel = parse_selector(".glyphicon-lock, .fa-lock, .icon-lock")?;

    let mut seen = HashSet::new();
    let mut chapters = Vec::new();
    for item in doc.select(&item_sel) {
        let Some(link) = item.select(&link_sel).next() else {
            continue;
        };
        let url = strip_domain(&abs_url(base, link, "href"));
        if !seen.insert(url.clone()) {
            continue;
        }
        let raw_name = item
            .select(&title_sel)
            .next()
            .map_or_else(|| jsoup_text(link), jsoup_text);
        let normalized = normalize_medam_chapter_name(&raw_name);
        let name = if item.select(&lock_sel).next().is_some() {
            format!("🔒 {normalized}")
        } else {
            normalized
        };
        let date_upload = item
            .select(&meta_sel)
            .next()
            .map_or(0, |el| parse_medam_chapter_date(&jsoup_text(el)));
        let parsed_num = MEDAM_CHAPTER_NUM_RE
            .as_ref()
            .and_then(|re| re.find(&name))
            .and_then(|m| m.as_str().replace(',', ".").parse::<f64>().ok())
            .filter(|n| n.is_finite());
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32"
        )]
        let chapter_number = parsed_num.map_or(-1.0, |n| n as f32);
        let number = Some(ext_common::metadata::chapter_number_string(
            parsed_num.unwrap_or(f64::NAN),
        ));
        chapters.push(SChapter {
            url,
            name,
            chapter_number,
            number,
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn normalize_medam_chapter_name(raw_name: &str) -> String {
    let Some(matched) = MEDAM_CHAPTER_NAME_RE
        .as_ref()
        .and_then(|re| re.find(raw_name))
    else {
        return raw_name.to_owned();
    };
    let with_chap = CHAPTER_WORD_RE.as_ref().map_or_else(
        || matched.as_str().to_owned(),
        |re| re.replace_all(matched.as_str(), "Chap").into_owned(),
    );
    MULTI_SPACE_RE.as_ref().map_or_else(
        || with_chap.clone(),
        |re| re.replace_all(&with_chap, " ").into_owned(),
    )
}

pub(crate) fn find_chapter_manga_link(
    doc: &Html,
    base: &Url,
    selector: &str,
    medam_layout: bool,
) -> Result<Option<String>, SourceError> {
    if medam_layout {
        let sel = parse_selector("a[href*=\"/truyen/\"]")?;
        if let Some(el) = doc
            .select(&sel)
            .find(|el| own_text(*el) == "DS. Chương")
            .or_else(|| doc.select(&sel).next())
        {
            let href = abs_url(base, el, "href");
            return Ok((!href.is_empty()).then_some(href));
        }
        return Ok(None);
    }
    let sel = parse_selector(selector)?;
    Ok(doc
        .select(&sel)
        .next()
        .map(|el| abs_url(base, el, "href"))
        .filter(|href| !href.is_empty()))
}

fn next_element_sibling(el: ElementRef<'_>) -> Option<ElementRef<'_>> {
    let mut current = el.next_sibling();
    while let Some(node) = current {
        if matches!(node.value(), Node::Element(_)) {
            return ElementRef::wrap(node);
        }
        current = node.next_sibling();
    }
    None
}

fn dedup_mangas(iter: impl Iterator<Item = SManga>) -> Vec<SManga> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for manga in iter {
        if seen.insert(manga.url.clone()) {
            out.push(manga);
        }
    }
    out
}

pub(crate) fn apply_tusach_details(doc: &Html, manga: &mut SManga) -> Result<(), SourceError> {
    let strong_sel = parse_selector("strong")?;
    manga.artist = doc.select(&strong_sel).find_map(|strong| {
        if !jsoup_text(strong).to_lowercase().contains("minh họa") {
            return None;
        }
        let next = next_element_sibling(strong)?;
        if next.value().name() != "span" {
            return None;
        }
        let text = jsoup_text(next);
        (!is_placeholder(&text)).then_some(text)
    });
    let rating_val_sel = parse_selector("meta[itemprop=ratingValue]")?;
    let rating_cnt_sel = parse_selector("meta[itemprop=reviewCount]")?;
    let rating_val = doc
        .select(&rating_val_sel)
        .next()
        .and_then(|el| el.attr("content"))
        .and_then(|v| v.parse::<f64>().ok());
    let rating_votes = doc
        .select(&rating_cnt_sel)
        .next()
        .and_then(|el| el.attr("content"))
        .and_then(|v| v.parse::<i32>().ok());
    manga.rating = rating_val.and_then(|v| rating_from_scale(v, 10.0, rating_votes));
    let views = doc.select(&strong_sel).find_map(|strong| {
        if !jsoup_text(strong).to_lowercase().contains("tổng lượt xem") {
            return None;
        }
        let next = next_element_sibling(strong)?;
        if next.value().name() != "span" {
            return None;
        }
        next.attr("title").and_then(|v| v.parse::<i64>().ok())
    });
    manga.stats = MangaStats {
        views,
        likes: None,
        followers: None,
    };
    if !manga.genres.is_empty() {
        manga.original_language = manga
            .genres
            .iter()
            .find_map(|genre| comic_type_language(genre))
            .map(str::to_owned);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_chapter_names_like_kotlin() {
        assert_eq!(
            normalize_chapter_name("Truyện ABC – chap 12.5"),
            "Chap 12.5"
        );
        assert_eq!(normalize_chapter_name("Truyện ABC -   CHAP   3"), "Chap 3");
        assert_eq!(
            normalize_chapter_name("Truyện ABC – Ngoại truyện"),
            "Ngoại truyện"
        );
        assert_eq!(
            normalize_chapter_name("Truyện ABC - Phần cuối"),
            "Phần cuối"
        );
    }

    #[test]
    fn parses_search_json_and_handles_false_img() {
        let body = r#"{"data":[{"title":"A","link":"https://site.com/truyen-tranh/a/","img":"https://site.com/a-150x150.jpg"},{"title":"B","link":"https://site.com/truyen-tranh/b/","img":false},{"title":"C","link":"https://site.com/other/c/","img":false}]}"#;
        let page = parse_search_json(body, "truyen-tranh").unwrap();
        assert_eq!(page.mangas.len(), 2);
        assert_eq!(page.mangas.first().unwrap().url, "/truyen-tranh/a/");
        assert!(
            page.mangas
                .first()
                .unwrap()
                .thumbnail_url
                .as_deref()
                .unwrap()
                .contains("#fallback-url:")
        );
        assert_eq!(page.mangas.get(1).unwrap().url, "/truyen-tranh/b/");
        assert_eq!(page.mangas.get(1).unwrap().thumbnail_url, None);
    }
}
