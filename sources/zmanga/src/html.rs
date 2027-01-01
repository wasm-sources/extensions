use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn elements_text<'a>(elements: impl IntoIterator<Item = ElementRef<'a>>) -> String {
    elements
        .into_iter()
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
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

pub(crate) fn resolve_url(base: &Url, raw: &str) -> String {
    let value = raw.trim();
    if value.is_empty() {
        return String::new();
    }
    if (value.starts_with("http://") || value.starts_with("https://")) && Url::parse(value).is_ok()
    {
        return value.to_owned();
    }
    if value.starts_with("//") {
        let with_scheme = format!("{}:{value}", base.scheme());
        if Url::parse(&with_scheme).is_ok() {
            return with_scheme;
        }
    }
    base.join(value).map_or_default(Into::into)
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    el.attr(attr)
        .map_or_else(String::new, |value| resolve_url(base, value))
}

pub(crate) fn elements_abs_url<'a>(
    base: &Url,
    elements: impl IntoIterator<Item = ElementRef<'a>>,
    attr: &str,
) -> String {
    elements
        .into_iter()
        .find_map(|el| {
            el.attr(attr)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| resolve_url(base, value))
        })
        .unwrap_or_default()
}

pub(crate) fn elements_attr<'a>(
    elements: impl IntoIterator<Item = ElementRef<'a>>,
    attr: &str,
) -> Option<&'a str> {
    elements.into_iter().find_map(|el| el.attr(attr))
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = percent_decode(parsed.path());
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(&percent_decode(query));
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(&percent_decode(fragment));
            }
            out
        },
    )
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        if byte == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                bytes.get(i + 1).copied().and_then(hex_val),
                bytes.get(i + 2).copied().and_then(hex_val),
            )
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(byte);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_owned())
}

const fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_jsoup_text_and_own_text() -> Result<(), Box<dyn std::error::Error>> {
        let html = Html::parse_document(
            "<div class=\"a\">  Chapter 45 <span class=\"date\">Desember 30, 2022</span></div>",
        );
        let sel = parse_selector("div.a")?;
        let el = html.select(&sel).next().ok_or("missing div.a")?;
        assert_eq!(jsoup_text(el), "Chapter 45 Desember 30, 2022");
        assert_eq!(own_text(el), "Chapter 45");
        Ok(())
    }

    #[test]
    fn strip_domain_preserves_path_query_and_fragment() {
        assert_eq!(
            strip_domain("https://www.maid.my.id/manga/lust-geass/"),
            "/manga/lust-geass/"
        );
        assert_eq!(
            strip_domain("https://example.com/a/b?x=1#top"),
            "/a/b?x=1#top"
        );
        assert_eq!(
            strip_domain("https://crotpedia.net/baca/series/love-potion-no-5%e2%98%86/"),
            "/baca/series/love-potion-no-5☆/"
        );
    }

    #[test]
    fn resolve_url_preserves_unicode_in_absolute_urls() -> Result<(), Box<dyn std::error::Error>> {
        let base = Url::parse("https://www.maid.my.id/advanced-search/")?;
        assert_eq!(
            resolve_url(
                &base,
                "https://i0.wp.com/example.com/a……b.jpg?resize=225,310"
            ),
            "https://i0.wp.com/example.com/a……b.jpg?resize=225,310"
        );
        assert_eq!(
            resolve_url(&base, "/img/1.jpg"),
            "https://www.maid.my.id/img/1.jpg"
        );
        Ok(())
    }
}
