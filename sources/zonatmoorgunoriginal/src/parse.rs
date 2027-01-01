use std::collections::HashSet;

use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use ext_common::markdown::MarkdownDescription;
use scraper::{ElementRef, Html, Selector};
use serde_json::{Map, Value};
use url::Url;

use crate::filters::Genre;
use crate::{BASE_URL, LIBRARY_PREFIX, MANGA_URL_KEY};

const DATE_FORMAT: &str = "%d/%m/%Y";
const ALT_TITLES_LABEL: &str = "Títulos alternativos";
const CHAPTER_NAME_PREFIX: &str = "Capítulo ";
const GENRE_ID_PREFIX: &str = "gender_";

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

pub(crate) fn base() -> Result<Url, SourceError> {
    Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))
}

fn sel(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn text_of(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn first<'a>(scope: ElementRef<'a>, css: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(scope.select(&sel(css)?).next())
}

fn absolute(raw: &str) -> Option<String> {
    base().ok()?.join(raw).ok().map(String::from)
}

fn abs_attr(el: ElementRef<'_>, attr: &str) -> Option<String> {
    el.value()
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(absolute)
}

pub(crate) fn identity_url(title: &str, kind: Option<&str>) -> String {
    let title = title.to_lowercase();
    match kind {
        Some(kind) => format!("/biblioteca?title={title}&type={kind}"),
        None => format!("/biblioteca?title={title}"),
    }
}

pub(crate) fn canonical_path(raw: &str) -> Result<String, SourceError> {
    let url = base()?
        .join(raw)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let path = url.path();
    if path.starts_with(LIBRARY_PREFIX) {
        Ok(path.to_owned())
    } else {
        Err(SourceError::Other("Unsupported manga URL".to_owned()))
    }
}

pub(crate) fn manga_type(canonical: &str) -> Option<&str> {
    canonical.split('/').filter(|part| !part.is_empty()).nth(1)
}

pub(crate) fn without_domain(raw: &str) -> String {
    let Ok(url) = Url::parse(raw) else {
        return raw.to_owned();
    };
    let mut out = url.path().to_owned();
    if let Some(query) = url.query() {
        out.push('?');
        out.push_str(query);
    }
    if let Some(fragment) = url.fragment() {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

fn plain_manga(
    url: String,
    title: String,
    thumbnail_url: Option<String>,
    memo: Map<String, Value>,
) -> SManga {
    SManga {
        url,
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: STATUS_UNKNOWN,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo,
        ..Default::default()
    }
}

fn library_manga(element: ElementRef<'_>) -> Result<Option<SManga>, SourceError> {
    let Some(link) = first(element, r#"a[href*="/library/"]"#)? else {
        return Ok(None);
    };
    let href = abs_attr(link, "href").unwrap_or_default();
    let canonical = canonical_path(&href)?;
    let kind = manga_type(&canonical).map(str::to_owned);
    let Some(title_el) = first(link, ".thumbnail-title h4")? else {
        return Ok(None);
    };
    let Some(title) = title_el.value().attr("title").filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    let thumbnail = first(link, "img.cover-bg-img")?.and_then(|img| abs_attr(img, "src"));
    let mut memo = Map::new();
    memo.insert(MANGA_URL_KEY.to_owned(), Value::String(canonical));
    Ok(Some(plain_manga(
        identity_url(title, kind.as_deref()),
        title.to_owned(),
        thumbnail,
        memo,
    )))
}

pub(crate) fn library_page(doc: &Html) -> Result<MangasPage, SourceError> {
    let root = doc.root_element();
    let element_sel = sel("#library-grid .element")?;
    let mut mangas = Vec::new();
    for element in root.select(&element_sel) {
        if let Some(manga) = library_manga(element)? {
            mangas.push(manga);
        }
    }
    let next_sel = sel(r#"a[rel="next"]"#)?;
    Ok(MangasPage {
        mangas,
        has_next_page: root.select(&next_sel).next().is_some(),
    })
}

pub(crate) fn latest_page(doc: &Html) -> Result<MangasPage, SourceError> {
    let root = doc.root_element();
    let row_sel = sel(".upload-file-row")?;
    let mut seen = HashSet::new();
    let mut mangas = Vec::new();
    for row in root.select(&row_sel) {
        let Some(title_el) = first(row, ".upc__title")? else {
            continue;
        };
        let title = text_of(title_el);
        if title.is_empty() {
            continue;
        }
        let kind = row.value().attr("data-zt-type").filter(|t| !t.is_empty());
        let identity = identity_url(&title, kind);
        if !seen.insert(identity.clone()) {
            continue;
        }
        let thumbnail = first(row, "img.upc__img")?.and_then(|img| abs_attr(img, "src"));
        mangas.push(plain_manga(identity, title, thumbnail, Map::new()));
    }
    let next_sel = sel(r#"a[rel="next"]"#)?;
    Ok(MangasPage {
        mangas,
        has_next_page: root.select(&next_sel).next().is_some(),
    })
}

fn joined_texts(root: ElementRef<'_>, css: &str) -> Result<Option<String>, SourceError> {
    let selector = sel(css)?;
    let joined = root
        .select(&selector)
        .map(text_of)
        .collect::<Vec<_>>()
        .join(", ");
    Ok((!joined.is_empty()).then_some(joined))
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn genre_names(root: ElementRef<'_>) -> Result<Vec<String>, SourceError> {
    let selector = sel(".zt-hd__kicker > :not(.zt-hd__state), a.zt-hd__genre")?;
    let mut names: Vec<String> = Vec::new();
    for el in root.select(&selector) {
        let name = capitalize(&text_of(el));
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(names)
}

fn status_code(root: ElementRef<'_>) -> Result<i32, SourceError> {
    let states: [(&str, i32); 4] = [
        (".zt-hd__state--publishing", STATUS_ONGOING),
        (".zt-hd__state--ended", STATUS_COMPLETED),
        (".zt-hd__state--hiatus", STATUS_ON_HIATUS),
        (".zt-hd__state--cancelled", STATUS_CANCELLED),
    ];
    for (css, status) in states {
        if first(root, css)?.is_some() {
            return Ok(status);
        }
    }
    Ok(STATUS_UNKNOWN)
}

fn alt_titles(root: ElementRef<'_>, title: &str) -> Result<Vec<String>, SourceError> {
    let mut titles: Vec<String> = Vec::new();
    if let Some(line) = first(root, "p.zt-hd__alt")? {
        titles.extend(text_of(line).split("; ").map(str::to_owned));
    }
    let alt_sel = sel("details.zt-hd__alts summary span, details.zt-hd__alts li")?;
    titles.extend(root.select(&alt_sel).map(text_of));
    let mut distinct: Vec<String> = Vec::new();
    for alt in titles {
        if alt != title && !distinct.contains(&alt) {
            distinct.push(alt);
        }
    }
    Ok(distinct)
}

pub(crate) fn details(doc: &Html) -> Result<SManga, SourceError> {
    let root = doc.root_element();
    let title = first(root, "h1.zt-hd__title")?
        .map(text_of)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let thumbnail_url = first(root, ".zt-hd__cover img")?.and_then(|img| abs_attr(img, "src"));
    let author = joined_texts(root, r#".zt-hd__facts a[href*="filter_by=author"]"#)?;
    let artist = joined_texts(root, r#".zt-hd__facts a[href*="filter_by=artist"]"#)?;
    let genres = genre_names(root)?;
    let alt_titles = alt_titles(root, &title)?;
    let mut markdown = MarkdownDescription::default();
    if let Some(synopsis) = first(root, "#manga-synopsis")? {
        markdown.description_html(&synopsis.inner_html(), BASE_URL, false);
    }
    markdown.alt_titles(&alt_titles, ALT_TITLES_LABEL);
    Ok(SManga {
        url: String::new(),
        title: Some(title),
        artist,
        author,
        description: markdown.build(),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        alt_titles,
        genres,
        original_language: first(root, r#".zt-hd__kicker > a[href*="type="]"#)?
            .map(text_of)
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        status: status_code(root)?,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(raw.trim(), DATE_FORMAT) else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .map_or(0, |start| start.timestamp_millis())
}

pub(crate) fn chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let root = doc.root_element();
    let row_sel = sel("li.upload-link")?;
    let link_sel = sel(r#".chapter-detail a[href*="/view_uploads/"]"#)?;
    let group_sel = sel(r#"a[href*="/groups/"]"#)?;
    let mut chapters: Vec<SChapter> = Vec::new();
    for row in root.select(&row_sel) {
        let number = row.value().attr("data-chapter-number").unwrap_or_default();
        let date_text = first(row, ".text-muted.small")?.map(text_of);
        let date_upload = parse_date(
            date_text
                .as_deref()
                .and_then(|text| text.rsplit(' ').next()),
        );
        for link in row.select(&link_sel) {
            let url = without_domain(&abs_attr(link, "href").unwrap_or_default());
            if chapters.iter().any(|chapter| chapter.url == url) {
                continue;
            }
            let scanlator = link
                .parent()
                .and_then(ElementRef::wrap)
                .and_then(|parent| parent.select(&group_sel).next())
                .map(text_of);
            chapters.push(SChapter {
                url,
                name: format!("{CHAPTER_NAME_PREFIX}{number}"),
                date_upload,
                chapter_number: -1.0,
                scanlators: scanlator.iter().cloned().collect(),
                scanlator,
                memo: Map::new(),
                ..Default::default()
            });
        }
    }
    Ok(chapters)
}

pub(crate) fn pages(doc: &Html) -> Result<Vec<Page>, SourceError> {
    let img_sel = sel("#reader-wrap img.reader-image")?;
    Ok(doc
        .root_element()
        .select(&img_sel)
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_attr(img, "src").unwrap_or_default()),
            music_key: None,
        })
        .collect())
}

pub(crate) fn genres(doc: &Html) -> Result<Vec<Genre>, SourceError> {
    let label_sel = sel(r#"label[for^="gender_"]"#)?;
    Ok(doc
        .root_element()
        .select(&label_sel)
        .map(|label| {
            let for_attr = label.value().attr("for").unwrap_or_default();
            Genre {
                name: text_of(label),
                id: for_attr
                    .strip_prefix(GENRE_ID_PREFIX)
                    .unwrap_or(for_attr)
                    .to_owned(),
            }
        })
        .collect())
}
