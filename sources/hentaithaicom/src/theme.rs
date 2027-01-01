use std::collections::HashMap;
use std::sync::LazyLock;

use ext_common::api::{Filter, FilterChange, SManga, SourceError, UpdateStrategy};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use url::Url;

use crate::layer::layered_image_url;
use crate::markdown::MarkdownDescription;

pub(crate) const POPULAR_TAG_ID: &str = "3";
const ARTIST: &str = "Artist";
const GROUP: &str = "Group";

static GALLERY_PATH_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^/t(\d+)$").ok());
static TAG_PATH_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^/tag-(\d+)$").ok());
static TOPIC_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^(\d+)\.\d+$").ok());
static COVER_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"\.(post_\w+)\s*\{\s*background-image:\s*url\('([^']+)'\)(?:,\s*url\('([^']+)'\))?")
        .ok()
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SortOrder {
    Popular,
    Latest,
    Day,
    Week,
    Month,
    Year,
}

impl SortOrder {
    pub(crate) const ALL: [Self; 6] = [
        Self::Popular,
        Self::Latest,
        Self::Day,
        Self::Week,
        Self::Month,
        Self::Year,
    ];

    pub(crate) const fn title(self) -> &'static str {
        match self {
            Self::Popular => "เรื่องเด่น",
            Self::Latest => "ล่าสุด",
            Self::Day => "อันดับวัน",
            Self::Week => "อันดับสัปดาห์",
            Self::Month => "อันดับเดือน",
            Self::Year => "อันดับปี",
        }
    }

    pub(crate) const fn ranking_path(self) -> Option<&'static str> {
        match self {
            Self::Popular | Self::Latest => None,
            Self::Day => Some("top-day/"),
            Self::Week => Some("top-week/"),
            Self::Month => Some("top-month/"),
            Self::Year => Some("top-year/"),
        }
    }

    pub(crate) fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or(Self::Popular)
    }
}

pub(crate) fn sort_filter() -> Filter {
    Filter::Select {
        name: "เรียงตาม".to_owned(),
        values: SortOrder::ALL
            .iter()
            .map(|order| order.title().to_owned())
            .collect(),
        default: 0,
    }
}

pub(crate) fn tag_filter(tags: &[(String, String)]) -> Filter {
    let mut values = Vec::with_capacity(tags.len() + 1);
    values.push("ทั้งหมด".to_owned());
    values.extend(tags.iter().map(|(name, _)| name.clone()));
    Filter::Select {
        name: "แท็ก".to_owned(),
        values,
        default: 0,
    }
}

pub(crate) fn parse_filter_selection(filters: &[FilterChange]) -> (SortOrder, Option<usize>) {
    let mut sort = SortOrder::Popular;
    let mut tag_index = None;
    for change in filters {
        match change.position {
            0 => {
                if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok()) {
                    sort = SortOrder::from_index(idx);
                }
            }
            1 => {
                if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok())
                    && idx > 0
                {
                    tag_index = Some(idx - 1);
                }
            }
            _ => {}
        }
    }
    (sort, tag_index)
}

pub(crate) fn parse_tags(doc: &Html) -> Result<Vec<(String, String)>, SourceError> {
    let selector = parse_selector("a[href^=\"/tag-\"]")?;
    let Some(re) = TAG_PATH_RE.as_ref() else {
        return Err(SourceError::Other("invalid tag regex".to_owned()));
    };
    Ok(doc
        .select(&selector)
        .filter_map(|link| {
            let href = link.attr("href")?;
            let id = re.captures(href)?.get(1)?.as_str().to_owned();
            Some((jsoup_text(link), id))
        })
        .collect())
}

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&sel).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

pub(crate) fn abs_url_opt(base: &Url, el: ElementRef<'_>, attr: &str) -> Option<String> {
    let value = el.attr(attr)?.trim();
    if value.is_empty() {
        return None;
    }
    base.join(value).ok().map(Into::into)
}

pub(crate) fn element_image_url(base: &Url, el: ElementRef<'_>) -> String {
    let src = abs_url_opt(base, el, "src").unwrap_or_default();
    let layer = abs_url_opt(base, el, "data-layer");
    layered_image_url(&src, layer.as_deref())
}

pub(crate) fn site_url(base_url: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base_url.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

pub(crate) fn query_param(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

pub(crate) fn gallery_id(url: &Url) -> Option<i32> {
    let path = url.path();
    if let Some(re) = GALLERY_PATH_RE.as_ref()
        && let Some(caps) = re.captures(path)
        && let Some(id) = caps.get(1).and_then(|m| m.as_str().parse::<i32>().ok())
    {
        return Some(id);
    }
    if path != "/forum/index.php" {
        return None;
    }
    let topic = query_param(url, "topic")?;
    TOPIC_RE
        .as_ref()?
        .captures(&topic)?
        .get(1)?
        .as_str()
        .parse::<i32>()
        .ok()
}

pub(crate) fn manga_url(link: &str) -> Result<String, SourceError> {
    let parsed = Url::parse(link)
        .map_err(|error| SourceError::Other(format!("invalid gallery url {link}: {error}")))?;
    let id = gallery_id(&parsed)
        .ok_or_else(|| SourceError::Other(format!("missing gallery id in {link}")))?;
    Ok(format!("t{id}"))
}

pub(crate) fn css_card_list_parse(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let style_sel = parse_selector("style")?;
    let mut covers = HashMap::new();
    if let Some(re) = COVER_RE.as_ref() {
        for style in doc.select(&style_sel) {
            let data: String = style.text().collect();
            for caps in re.captures_iter(&data) {
                if let (Some(post_class), Some(first)) = (caps.get(1), caps.get(2)) {
                    let cover = match caps.get(3).filter(|m| !m.as_str().is_empty()) {
                        Some(second) => layered_image_url(second.as_str(), Some(first.as_str())),
                        None => first.as_str().to_owned(),
                    };
                    covers.insert(post_class.as_str().to_owned(), cover);
                }
            }
        }
    }
    let card_sel = parse_selector("a.col-6")?;
    let post_sel = parse_selector(".doujin_post")?;
    let title_sel = parse_selector(".doujin_frame_h")?;
    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        let Some(post) = card.select(&post_sel).next() else {
            continue;
        };
        let href = abs_url_opt(base, card, "href").unwrap_or_default();
        let url = manga_url(&href)?;
        let title = card
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other(format!("missing card title for {url}")))?;
        let thumbnail_url = post
            .attr("class")
            .unwrap_or_default()
            .split_whitespace()
            .find_map(|class_name| covers.get(class_name).cloned());
        mangas.push(SManga {
            url,
            title: Some(title),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

pub(crate) struct DetailsInput<'a> {
    pub doc: &'a Html,
    pub base: &'a Url,
    pub url: String,
    pub title: String,
    pub details: ElementRef<'a>,
    pub alt_title: Option<String>,
    pub page_selector: &'a str,
}

pub(crate) fn build_manga_details<F>(
    input: DetailsInput<'_>,
    tag_label: F,
) -> Result<SManga, SourceError>
where
    F: Fn(ElementRef<'_>) -> (Option<String>, String),
{
    let DetailsInput {
        doc,
        base,
        url,
        title,
        details,
        alt_title,
        page_selector,
    } = input;
    let tag_sel = parse_selector("a[href^=\"/tag-\"]")?;
    let mut grouped: Vec<(Option<String>, Vec<String>)> = Vec::new();
    for tag in details.select(&tag_sel) {
        let (category, name) = tag_label(tag);
        if let Some((_, list)) = grouped.iter_mut().find(|(cat, _)| *cat == category) {
            list.push(name);
        } else {
            grouped.push((category, vec![name]));
        }
    }
    let artists = grouped
        .iter()
        .find(|(cat, _)| cat.as_deref() == Some(ARTIST))
        .map(|(_, list)| list.join(", "));
    let groups = grouped
        .iter()
        .find(|(cat, _)| cat.as_deref() == Some(GROUP))
        .map(|(_, list)| list.join(", "));
    let genres: Vec<String> = grouped
        .into_iter()
        .filter(|(cat, _)| !matches!(cat.as_deref(), Some(ARTIST | GROUP)))
        .flat_map(|(_, list)| list)
        .collect();
    let genre = (!genres.is_empty()).then(|| genres.join(", "));

    let page_sel = parse_selector(page_selector)?;
    let thumbnail_url = doc
        .select(&page_sel)
        .next()
        .map(|el| element_image_url(base, el))
        .filter(|s| !s.is_empty());

    let card_text_sel = parse_selector("p.card-text")?;
    let synopsis = details.select(&card_text_sel).next().map(jsoup_text);
    let mut md = MarkdownDescription::default();
    md.description(synopsis.as_deref());
    if let Some(alt) = alt_title {
        md.alt_titles(&[alt]);
    }

    Ok(SManga {
        url,
        title: Some(title),
        author: artists.clone().or(groups),
        artist: artists,
        thumbnail_url,
        description: md.build(),
        genre,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        ..SManga::default()
    })
}
