use ego_tree::NodeId;
use ext_common::api::{MangasPage, SManga, SourceError};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use std::sync::LazyLock;
use url::Url;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

static COMIC_ID_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"comicId[^:]*:(\d+)").ok());

pub fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| SourceError::Other(format!("selector {css}: {error:?}")))
}

fn normalize(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn element_text(element: ElementRef<'_>) -> String {
    normalize(&element.text().collect::<String>())
}

pub fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    element
        .value()
        .attr(attr)
        .and_then(|value| base.join(value).ok())
        .map_or_else(String::new, |url| url.to_string())
}

fn select_all<'a>(scope: ElementRef<'a>, css: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let sel = selector(css)?;
    Ok(scope.select(&sel).collect())
}

fn first<'a>(scope: ElementRef<'a>, css: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let sel = selector(css)?;
    Ok(scope.select(&sel).next())
}

fn is_link(element: ElementRef<'_>) -> bool {
    element.value().name() == "a" && element.value().attr("href").is_some()
}

fn has_link_child(element: ElementRef<'_>) -> bool {
    element.children().filter_map(ElementRef::wrap).any(is_link)
}

fn closest_link(element: ElementRef<'_>) -> Option<ElementRef<'_>> {
    std::iter::successors(Some(element), |current| {
        current.parent().and_then(ElementRef::wrap)
    })
    .find(|candidate| is_link(*candidate) || has_link_child(*candidate))
}

fn link_within(anchor: ElementRef<'_>) -> Result<Option<ElementRef<'_>>, SourceError> {
    if is_link(anchor) {
        return Ok(Some(anchor));
    }
    first(anchor, "a[href]")
}

pub fn flatten_chunks(doc: &mut Html) -> Result<(), SourceError> {
    let chunks: Vec<(NodeId, String)> = doc
        .select(&selector("div[hidden][id^=\"S:\"]")?)
        .map(|chunk| {
            (
                chunk.id(),
                chunk.value().attr("id").unwrap_or_default().to_owned(),
            )
        })
        .collect();
    for (chunk, chunk_id) in chunks {
        let placeholder_id = format!("P:{}", chunk_id.strip_prefix("S:").unwrap_or(&chunk_id));
        let placeholder = doc
            .select(&selector(&format!("[id=\"{placeholder_id}\"]"))?)
            .next()
            .map(|element| element.id());
        let Some(placeholder) = placeholder else {
            continue;
        };
        let children: Vec<NodeId> = doc
            .tree
            .get(chunk)
            .map_or_default(|node| node.children().map(|child| child.id()).collect());
        for child in children {
            if let Some(mut target) = doc.tree.get_mut(placeholder) {
                target.insert_id_before(child);
            }
        }
        if let Some(mut target) = doc.tree.get_mut(placeholder) {
            target.detach();
        }
        if let Some(mut target) = doc.tree.get_mut(chunk) {
            target.detach();
        }
    }
    Ok(())
}

pub fn parse_listing(
    doc: &Html,
    base: &Url,
    page: i32,
    map_path: fn(&str, &str) -> String,
) -> Result<MangasPage, SourceError> {
    let root = doc.root_element();
    let mut mangas = Vec::new();
    for img in select_all(root, "img[data-cover]")? {
        let anchor =
            closest_link(img).ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
        let link = link_within(anchor)?
            .ok_or_else(|| SourceError::Other("missing manga anchor".to_owned()))?;
        let href = Url::parse(&abs_url(base, link, "href"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut segments = href.path_segments().into_iter().flatten();
        let (Some(kind), Some(slug)) = (segments.next(), segments.next()) else {
            return Err(SourceError::Other("manga link without a slug".to_owned()));
        };
        let alt = img
            .value()
            .attr("alt")
            .ok_or_else(|| SourceError::Other("missing cover alt".to_owned()))?;
        mangas.push(SManga {
            url: map_path(kind, slug),
            title: Some(alt.to_owned()),
            thumbnail_url: Some(abs_url(base, img, "src")),
            ..SManga::default()
        });
    }
    let next = format!("a[href*=\"page={}\"]", page + 1);
    let has_next_page = first(root, &next)?.is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub fn comic_id_from_scripts(doc: &Html) -> Result<Option<String>, SourceError> {
    let Some(re) = COMIC_ID_RE.as_ref() else {
        return Ok(None);
    };
    for script in select_all(doc.root_element(), "script")? {
        let data: String = script.text().collect();
        if let Some(captures) = re.captures(&data)
            && let Some(id) = captures.get(1)
        {
            return Ok(Some(id.as_str().to_owned()));
        }
    }
    Ok(None)
}

fn dd_after_dt<'a>(
    root: ElementRef<'a>,
    label: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    let wanted = label.to_lowercase();
    for dt in select_all(root, "dt")? {
        if !element_text(dt).to_lowercase().contains(&wanted) {
            continue;
        }
        if let Some(dd) = dt.next_siblings().find_map(ElementRef::wrap)
            && dd.value().name() == "dd"
        {
            return Ok(Some(dd));
        }
    }
    Ok(None)
}

fn clock_badge_text(root: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    for badge in select_all(root, "span[data-slot=badge]")? {
        let has_clock = badge.children().filter_map(ElementRef::wrap).any(|child| {
            child.value().name() == "svg"
                && child
                    .value()
                    .attr("class")
                    .is_some_and(|class| class.split_whitespace().any(|c| c == "lucide-clock"))
        });
        if has_clock {
            return Ok(Some(element_text(badge)));
        }
    }
    Ok(None)
}

fn parse_status(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        _ => STATUS_UNKNOWN,
    }
}

fn joined_texts(root: ElementRef<'_>, css: &str) -> Result<Vec<String>, SourceError> {
    Ok(select_all(root, css)?
        .into_iter()
        .map(element_text)
        .collect())
}

pub struct Details {
    pub title: Option<String>,
    pub thumbnail_url: Option<String>,
    pub description: Option<String>,
    pub author: Option<String>,
    pub genres: Vec<String>,
    pub status: i32,
}

pub fn parse_details(doc: &Html, base: &Url) -> Result<Details, SourceError> {
    let root = doc.root_element();
    let title = first(root, "h1")?.map(element_text);
    let cover = match first(root, "img[data-cover]")? {
        Some(img) => Some(abs_url(base, img, "src")),
        None => first(root, "div.group img[src]")?.map(|img| abs_url(base, img, "src")),
    };
    let description = match first(root, "div.prose")? {
        Some(prose) => Some(element_text(prose)),
        None => first(root, "meta[name=description]")?.map(|meta| {
            meta.value()
                .attr("content")
                .unwrap_or_default()
                .trim()
                .to_owned()
        }),
    };
    let authors = joined_texts(root, "a[href^=\"/author/\"]")?.join(", ");
    let author = (!authors.trim().is_empty()).then_some(authors);
    let genres = joined_texts(root, "a[href^=\"/genre/\"]")?;
    let status_text = match dd_after_dt(root, "Status")? {
        Some(dd) => Some(element_text(dd)),
        None => clock_badge_text(root)?,
    };
    Ok(Details {
        title,
        thumbnail_url: cover,
        description,
        author,
        genres,
        status: parse_status(status_text.as_deref()),
    })
}

pub fn memo_map(comic_id: &str) -> Map<String, serde_json::Value> {
    let mut memo = Map::new();
    memo.insert(
        "comicId".to_owned(),
        serde_json::Value::String(comic_id.to_owned()),
    );
    memo
}
