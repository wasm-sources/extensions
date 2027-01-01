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

pub(crate) fn direct_child_elements<'a>(
    el: ElementRef<'a>,
    tag: &'a str,
) -> impl Iterator<Item = ElementRef<'a>> + 'a {
    el.children()
        .filter_map(ElementRef::wrap)
        .filter(move |child| child.value().name() == tag)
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

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn img_attr(base: &Url, el: ElementRef<'_>) -> String {
    if el.attr("data-lazy-src").is_some() {
        abs_url(base, el, "data-lazy-src")
    } else {
        abs_url(base, el, "src")
    }
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    let candidate = raw_url.replace(' ', "%20");
    Url::parse(&candidate).map_or_else(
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
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        if byte == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                bytes.get(i + 1).copied().and_then(hex_val),
                bytes.get(i + 2).copied().and_then(hex_val),
            )
        {
            decoded.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        decoded.push(byte);
        i += 1;
    }
    String::from_utf8(decoded).unwrap_or_else(|_| input.to_owned())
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

    fn doc(html: &str) -> Html {
        Html::parse_document(html)
    }

    fn first<'a>(html: &'a Html, css: &str) -> Result<ElementRef<'a>, Box<dyn std::error::Error>> {
        let selector = Selector::parse(css).map_err(|error| format!("{error}"))?;
        html.select(&selector)
            .next()
            .ok_or_else(|| format!("no element matches {css}").into())
    }

    #[test]
    fn text_is_whitespace_normalized_like_jsoup() -> Result<(), Box<dyn std::error::Error>> {
        let html = doc("<div class=\"x\">\n  Solo <b>Leveling</b>\n  End </div>");
        assert_eq!(jsoup_text(first(&html, ".x")?), "Solo Leveling End");
        Ok(())
    }

    #[test]
    fn own_text_skips_child_elements() -> Result<(), Box<dyn std::error::Error>> {
        let html = doc("<button>Genre <span>All</span></button>");
        assert_eq!(own_text(first(&html, "button")?), "Genre");
        Ok(())
    }

    #[test]
    fn strip_domain_decodes_unicode_like_java_uri() {
        assert_eq!(
            strip_domain("https://komikindo.ch/komik/37-5%E2%84%83-hidden-love/"),
            "/komik/37-5℃-hidden-love/"
        );
        assert_eq!(
            strip_domain("https://komikindo.ch/komik/a/?x=1#frag"),
            "/komik/a/?x=1#frag"
        );
        assert_eq!(strip_domain("not a url"), "not a url");
    }

    #[test]
    fn img_attr_prefers_data_lazy_src() -> Result<(), Box<dyn std::error::Error>> {
        let html = doc(
            "<img id=\"a\" data-lazy-src=\"/lazy.jpg\" src=\"/fallback.jpg\"><img id=\"b\" src=\"/normal.jpg\">",
        );
        let base = Url::parse("https://komikindo.ch/komik/a/")?;
        assert_eq!(
            img_attr(&base, first(&html, "#a")?),
            "https://komikindo.ch/lazy.jpg"
        );
        assert_eq!(
            img_attr(&base, first(&html, "#b")?),
            "https://komikindo.ch/normal.jpg"
        );
        Ok(())
    }
}
