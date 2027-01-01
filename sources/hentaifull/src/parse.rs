use std::sync::LazyLock;

use chrono::{NaiveDate, TimeZone};
use chrono_tz::America::Chicago;
use ext_common::api::{MangasPage, SChapter, SManga, SourceError, UpdateStrategy};
use ext_common::markdown::MarkdownDescription;
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use url::Url;

use crate::filters::Tag;

const DATE_FORMAT: &str = "%B %d, %Y";
const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

static ALT_TITLE_SEPARATOR: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\s+\|\s+|\s*/\s+").ok());

pub(crate) struct Document {
    pub html: Html,
    pub base: Url,
}

impl Document {
    pub(crate) fn parse(body: &str, response_url: &str) -> Result<Self, SourceError> {
        let html = Html::parse_document(body);
        let base = doc_base(&html, response_url)?;
        Ok(Self { html, base })
    }
}

fn doc_base(html: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    let base_sel = sel("base[href]")?;
    if let Some(base_el) = html.select(&base_sel).next()
        && let Some(href) = base_el.value().attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn sel(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn missing(what: &str) -> SourceError {
    SourceError::Other(format!("missing {what}"))
}

fn normalize(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text_of(el: ElementRef<'_>) -> String {
    normalize(&el.text().collect::<String>())
}

fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            scraper::Node::Text(text) => Some(text.text.as_ref()),
            scraper::Node::Element(element) if element.name() == "br" => Some(" "),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => None,
        })
        .collect();
    normalize(&raw)
}

fn abs_attr(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    el.value()
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
        .map_or_else(String::new, |url| url.to_string())
}

fn abs_attr_or_null(base: &Url, el: ElementRef<'_>, attr: &str) -> Option<String> {
    let value = abs_attr(base, el, attr);
    (!value.trim().is_empty()).then_some(value)
}

fn first<'a>(scope: ElementRef<'a>, css: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(scope.select(&sel(css)?).next())
}

fn path_segment(
    base: &Url,
    el: ElementRef<'_>,
    attr: &str,
    index: usize,
) -> Result<String, SourceError> {
    Url::parse(&abs_attr(base, el, attr))
        .ok()
        .and_then(|url| url.path_segments()?.nth(index).map(str::to_owned))
        .ok_or_else(|| missing("path segment"))
}

fn to_manga(
    base: &Url,
    element: ElementRef<'_>,
    link_selector: &str,
) -> Result<SManga, SourceError> {
    let link = first(element, link_selector)?.ok_or_else(|| missing("manga link"))?;
    let slug = path_segment(base, link, "href", 1)?;
    let title = text_of(link);
    let thumbnail_url = match first(element, "img")? {
        Some(img) => abs_attr_or_null(base, img, "data-original"),
        None => None,
    };
    Ok(SManga {
        url: slug,
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: STATUS_UNKNOWN,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn popular(doc: &Document) -> Result<MangasPage, SourceError> {
    let item_sel = sel(".ep-sidebar .list-sidebar li")?;
    let tag_sel = sel(".caption a.tag")?;
    let mut mangas: Vec<SManga> = Vec::new();
    for element in doc.html.select(&item_sel) {
        let mut manga = to_manga(&doc.base, element, ".tit a")?;
        manga.genre = Some(
            element
                .select(&tag_sel)
                .map(text_of)
                .collect::<Vec<_>>()
                .join(", "),
        );
        if !mangas.iter().any(|seen| seen.url == manga.url) {
            mangas.push(manga);
        }
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

pub(crate) fn listing(doc: &Document) -> Result<MangasPage, SourceError> {
    let item_sel = sel(".main-content .list_wrap li:has(.hentai-cover)")?;
    let mangas = doc
        .html
        .select(&item_sel)
        .map(|element| to_manga(&doc.base, element, ".title a"))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(MangasPage {
        mangas,
        has_next_page: has_next_page(doc)?,
    })
}

pub(crate) fn has_next_page(doc: &Document) -> Result<bool, SourceError> {
    Ok(doc
        .html
        .select(&sel(".pagination li.active + li")?)
        .next()
        .is_some())
}

pub(crate) fn tags(doc: &Document) -> Result<Vec<Tag>, SourceError> {
    let link_sel = sel(r#"a[href^="/tag/"]:has(.tag-name)"#)?;
    let name_sel = sel(".tag-name")?;
    let mut tags = Vec::new();
    for link in doc.html.select(&link_sel) {
        let slug = path_segment(&doc.base, link, "href", 1)?;
        if slug.is_empty() {
            continue;
        }
        let name = link
            .select(&name_sel)
            .next()
            .map(text_of)
            .ok_or_else(|| missing("tag name"))?;
        tags.push(Tag { name, slug });
    }
    Ok(tags)
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        _ => STATUS_UNKNOWN,
    }
}

fn info_links(info: ElementRef<'_>, label: &str) -> Result<Vec<String>, SourceError> {
    let line_sel = sel(".line")?;
    let text_sel = sel(".line-text")?;
    let content_sel = sel(".line-content a")?;
    let needle = format!("{label}:").to_lowercase();
    let mut links = Vec::new();
    for line in info.select(&line_sel) {
        if line
            .select(&text_sel)
            .any(|text| own_text(text).to_lowercase().contains(&needle))
        {
            links.extend(line.select(&content_sel).map(text_of));
        }
    }
    Ok(links)
}

fn info_status(info: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let line_sel = sel(".line")?;
    let text_sel = sel(".line-text")?;
    let content_sel = sel(".line-content")?;
    let needle = "status:".to_owned();
    for line in info.select(&line_sel) {
        if line
            .select(&text_sel)
            .any(|text| own_text(text).to_lowercase().contains(&needle))
            && let Some(content) = line.select(&content_sel).next()
        {
            return Ok(Some(text_of(content)));
        }
    }
    Ok(None)
}

fn joined_or_null(values: &[String]) -> Option<String> {
    let joined = values.join(", ");
    (!joined.is_empty()).then_some(joined)
}

pub(crate) fn manga_details(mut manga: SManga, doc: &Document) -> Result<SManga, SourceError> {
    let root = doc.html.root_element();
    let info = first(root, ".hentai-info")?.ok_or_else(|| missing(".hentai-info"))?;
    let title = first(root, ".main-head h1")?
        .map(text_of)
        .ok_or_else(|| missing("title"))?;
    let thumbnail = match first(root, ".comic-thumb-detail img")? {
        Some(img) => abs_attr_or_null(&doc.base, img, "src"),
        None => None,
    };
    let artists = info_links(info, "Artists")?;
    let groups = info_links(info, "Groups")?;
    let author_source = if groups.is_empty() { &artists } else { &groups };
    let mut genres = info_links(info, "Category")?;
    genres.extend(info_links(info, "Tags")?);
    let mut distinct: Vec<String> = Vec::new();
    for genre in genres {
        if !distinct.contains(&genre) {
            distinct.push(genre);
        }
    }
    let status = status_code(
        info_status(info)?
            .map(|status| status.to_lowercase())
            .as_deref(),
    );
    let chapter_count = doc.html.select(&sel("#chapter-list .citem")?).count();

    let mut md = MarkdownDescription::default();
    if let Some(desc) = first(root, ".desc")? {
        md.description_html(&desc.inner_html(), doc.base.as_str(), true);
    }
    let alt_titles = first(root, ".main-head .alternative")?
        .map_or_else(Vec::new, |el| split_alt_titles(&text_of(el), &title));
    md.alt_titles(&alt_titles, "Alternative Names");

    manga.title = Some(title);
    manga.thumbnail_url = thumbnail;
    manga.artist = joined_or_null(&artists);
    manga.author = joined_or_null(author_source);
    manga.genre = Some(distinct.join(", "));
    manga.status = status;
    manga.description = md.build();
    manga.update_strategy = if chapter_count == 1 && status == STATUS_COMPLETED {
        UpdateStrategy::OnlyFetchOnce
    } else {
        UpdateStrategy::AlwaysUpdate
    };
    Ok(manga)
}

fn split_alt_titles(text: &str, title: &str) -> Vec<String> {
    let Some(separator) = ALT_TITLE_SEPARATOR.as_ref() else {
        return Vec::new();
    };
    separator
        .split(text)
        .filter(|part| part.to_lowercase() != title.to_lowercase())
        .map(str::to_owned)
        .collect()
}

pub(crate) fn chapter_list(doc: &Document) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = sel("#chapter-list .citem")?;
    doc.html
        .select(&item_sel)
        .map(|element| {
            let link = first(element, "a")?.ok_or_else(|| missing("chapter link"))?;
            let url = Url::parse(&abs_attr(&doc.base, link, "href"))
                .ok()
                .map(|url| {
                    url.path_segments().map_or_else(String::new, |segments| {
                        segments.skip(1).collect::<Vec<_>>().join("/")
                    })
                })
                .ok_or_else(|| missing("chapter url"))?;
            let date_text = first(element, ".time")?.map(text_of);
            Ok(SChapter {
                url,
                name: text_of(link),
                date_upload: parse_site_date(date_text.as_deref()),
                chapter_number: -1.0,
                scanlator: None,
                memo: Map::new(),
                ..Default::default()
            })
        })
        .collect()
}

pub(crate) fn page_list(doc: &Document) -> Result<Vec<ext_common::api::Page>, SourceError> {
    let img_sel = sel(".chapter-content .item-photo img")?;
    Ok(doc
        .html
        .select(&img_sel)
        .enumerate()
        .map(|(index, img)| ext_common::api::Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_attr(&doc.base, img, "src")),
            music_key: None,
        })
        .collect())
}

fn parse_site_date(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    NaiveDate::parse_from_str(text.trim(), DATE_FORMAT)
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Chicago.from_local_datetime(&naive).earliest())
        .map_or(0, |time| time.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_dates_are_midnight_in_central_time() {
        let expected = Chicago
            .with_ymd_and_hms(2024, 5, 5, 0, 0, 0)
            .earliest()
            .map(|time| time.timestamp_millis());
        assert_eq!(expected, Some(parse_site_date(Some("May 5, 2024"))));
        assert_eq!(parse_site_date(Some("2024-05-05")), 0);
        assert_eq!(parse_site_date(None), 0);
    }

    #[test]
    fn alternative_titles_split_on_pipes_and_slashes() {
        assert_eq!(
            split_alt_titles("One | Two/ Three", "one"),
            vec!["Two".to_owned(), "Three".to_owned()]
        );
    }
}
