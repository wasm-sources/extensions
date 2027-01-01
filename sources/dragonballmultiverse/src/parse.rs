use ext_common::api::{Page, SChapter, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html, Selector};
use serde::Serialize;
use serde_json::Map;
use url::Url;

pub(crate) const CHAPTER_LIST_SELECTOR: &str = ".cadrelect.chapter";

#[derive(Serialize)]
pub(crate) struct PageLayout {
    pub scale: f32,
    pub balloons: Vec<BalloonBox>,
}

#[derive(Serialize)]
pub(crate) struct BalloonBox {
    pub text: String,
    pub left: f32,
    pub top: f32,
    pub width: f32,
}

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

fn text_of(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_attr(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    el.value()
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
        .map_or_else(String::new, |url| url.to_string())
}

pub(crate) fn path_without_domain(absolute: &str) -> String {
    let Ok(url) = Url::parse(absolute) else {
        return absolute.to_owned();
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

fn empty_manga(url: String, title: String) -> SManga {
    SManga {
        url,
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url: None,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn popular(doc: &Document) -> Result<Vec<SManga>, SourceError> {
    let item_sel = sel("#dbm-reads .dbm-read")?;
    let title_sel = sel("h3")?;
    let link_sel = sel("a")?;
    let img_sel = sel("img")?;
    doc.html
        .select(&item_sel)
        .map(|element| {
            let title = element
                .select(&title_sel)
                .next()
                .map(text_of)
                .ok_or_else(|| missing("h3"))?;
            let link = element
                .select(&link_sel)
                .next()
                .ok_or_else(|| missing("a"))?;
            let mut manga = empty_manga(
                path_without_domain(&abs_attr(&doc.base, link, "href")),
                title,
            );
            manga.thumbnail_url = element
                .select(&img_sel)
                .next()
                .map(|img| abs_attr(&doc.base, img, "src"));
            manga.description = element
                .children()
                .filter_map(ElementRef::wrap)
                .find(|child| child.value().name() == "div")
                .map(text_of);
            Ok(manga)
        })
        .collect()
}

pub(crate) fn chapters(doc: &Document) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = sel(CHAPTER_LIST_SELECTOR)?;
    let link_sel = sel("a[href]")?;
    let name_sel = sel("h4")?;
    let mut chapters = Vec::new();
    for element in doc.html.select(&item_sel) {
        let link = element
            .select(&link_sel)
            .next()
            .ok_or_else(|| missing("chapter link"))?;
        let name = element
            .select(&name_sel)
            .next()
            .map(text_of)
            .ok_or_else(|| missing("chapter name"))?;
        chapters.push(SChapter {
            url: path_without_domain(&abs_attr(&doc.base, link, "href")),
            name,
            date_upload: 0,
            chapter_number: -1.0,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

pub(crate) fn pages(doc: &Document) -> Result<Vec<Page>, SourceError> {
    let link_sel = sel(".pageslist a[href]")?;
    Ok(doc
        .html
        .select(&link_sel)
        .enumerate()
        .map(|(index, link)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: abs_attr(&doc.base, link, "href"),
            image_url: None,
            music_key: None,
        })
        .collect())
}

pub(crate) struct ImageLayout {
    pub raw_url: String,
    pub layout: PageLayout,
}

pub(crate) fn image_layout(doc: &Document) -> Result<ImageLayout, SourceError> {
    let element_sel = sel("#balloonsimg")?;
    let element = doc
        .html
        .select(&element_sel)
        .next()
        .ok_or_else(|| missing("#balloonsimg"))?;
    let raw_url = image_source(doc, element)?;
    let style = element.value().attr("style").unwrap_or("");
    let balloon_sel = sel(".balloon")?;
    let balloons = element
        .select(&balloon_sel)
        .map(|balloon| {
            let style = balloon.value().attr("style").unwrap_or("");
            BalloonBox {
                text: text_of(balloon),
                left: css_prop(style, "left"),
                top: css_prop(style, "top"),
                width: css_prop(style, "width"),
            }
        })
        .collect();
    let scale = substring_after(style, "scale(", "")
        .split_once(')')
        .map_or("", |(before, _)| before)
        .parse::<f32>()
        .unwrap_or(1.0);
    Ok(ImageLayout {
        raw_url,
        layout: PageLayout { scale, balloons },
    })
}

fn image_source(doc: &Document, element: ElementRef<'_>) -> Result<String, SourceError> {
    if element.value().attr("src").is_some() {
        return Ok(abs_attr(&doc.base, element, "src"));
    }
    let img_sel = sel("img")?;
    if let Some(img) = element.select(&img_sel).next() {
        return Ok(abs_attr(&doc.base, img, "src"));
    }
    let style = element.value().attr("style").unwrap_or("");
    let clean = remove_surrounding(
        remove_surrounding(
            substring_before(substring_after(style, "url(", style), ")"),
            "\"",
        ),
        "'",
    );
    if clean.starts_with("http") {
        Ok(clean.to_owned())
    } else {
        Ok(format!("https://www.dragonball-multiverse.com{clean}"))
    }
}

fn css_prop(style: &str, prop: &str) -> f32 {
    let value = substring_before(substring_after(style, &format!("{prop}:"), "0"), ";");
    value
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect::<String>()
        .parse::<f32>()
        .unwrap_or(0.0)
}

fn substring_after<'a>(text: &'a str, delimiter: &str, default: &'a str) -> &'a str {
    text.split_once(delimiter)
        .map_or(default, |(_, after)| after)
}

fn substring_before<'a>(text: &'a str, delimiter: &str) -> &'a str {
    text.split_once(delimiter)
        .map_or(text, |(before, _)| before)
}

fn remove_surrounding<'a>(text: &'a str, delimiter: &str) -> &'a str {
    if text.len() >= delimiter.len() * 2 && text.starts_with(delimiter) && text.ends_with(delimiter)
    {
        &text[delimiter.len()..text.len() - delimiter.len()]
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balloon_offsets_keep_only_digits_and_dots() {
        assert_eq!(css_prop("left: 12.5px; top: 3px", "left"), 12.5);
        assert_eq!(css_prop("left: -40px", "left"), 40.0);
        assert_eq!(css_prop("top: 1.2.3px", "top"), 0.0);
        assert_eq!(css_prop("color: red", "width"), 0.0);
    }

    #[test]
    fn surrounding_quotes_are_removed_once_each() {
        assert_eq!(remove_surrounding("\"x\"", "\""), "x");
        assert_eq!(remove_surrounding("x", "\""), "x");
        assert_eq!(remove_surrounding("\"", "\""), "\"");
    }

    #[test]
    fn chapter_links_drop_the_domain() {
        assert_eq!(
            path_without_domain(
                "https://www.dragonball-multiverse.com/en/chapters.html?comic=page&chapter=1"
            ),
            "/en/chapters.html?comic=page&chapter=1"
        );
    }
}
