use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn is_block_tag(name: &str) -> bool {
    matches!(
        name,
        "p" | "div"
            | "br"
            | "li"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "tr"
            | "td"
            | "th"
            | "blockquote"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "hr"
            | "ul"
            | "ol"
            | "dl"
            | "dt"
            | "dd"
            | "pre"
            | "table"
            | "figure"
            | "figcaption"
            | "nav"
            | "aside"
            | "main"
    )
}

fn collect_text(el: ElementRef<'_>, out: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(text) => out.push_str(text.text.as_ref()),
            Node::Element(tag) => {
                let block = is_block_tag(tag.name());
                if block {
                    out.push(' ');
                }
                if let Some(child_el) = ElementRef::wrap(child) {
                    collect_text(child_el, out);
                }
                if block {
                    out.push(' ');
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    collect_text(el, &mut raw);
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

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    let Some(trimmed) = el.attr(attr).map(str::trim) else {
        return String::new();
    };
    if trimmed.is_empty() {
        return String::new();
    }
    if (trimmed.starts_with("http://") || trimmed.starts_with("https://"))
        && Url::parse(trimmed).is_ok()
    {
        return trimmed.to_owned();
    }
    base.join(trimmed).map_or_default(Into::into)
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

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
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
        let html = doc("<div class=\"x\"><p>Line 1.</p><p>Line 2<br>Line 3</p></div>");
        assert_eq!(jsoup_text(first(&html, ".x")?), "Line 1. Line 2 Line 3");
        Ok(())
    }

    #[test]
    fn abs_url_preserves_spaces_in_absolute_urls() -> Result<(), Box<dyn std::error::Error>> {
        let html = doc("<img src=\"https://img.example.com/a/b (2).webp\">");
        let base = Url::parse("https://hentaicrot.com/")?;
        assert_eq!(
            abs_url(&base, first(&html, "img")?, "src"),
            "https://img.example.com/a/b (2).webp"
        );
        Ok(())
    }

    #[test]
    fn abs_url_resolves_relative_paths() -> Result<(), Box<dyn std::error::Error>> {
        let html = doc("<a href=\"/manga/x/\">x</a>");
        let base = Url::parse("https://hentaicrot.com/page/2/")?;
        assert_eq!(
            abs_url(&base, first(&html, "a")?, "href"),
            "https://hentaicrot.com/manga/x/"
        );
        Ok(())
    }

    #[test]
    fn strip_domain_decodes_utf8_and_keeps_query_and_fragment() {
        assert_eq!(
            strip_domain("https://hentaicrot.com/love-live-motherʼs-mine/"),
            "/love-live-motherʼs-mine/"
        );
        assert_eq!(
            strip_domain("https://hentaicrot.com/a/?x=1#frag"),
            "/a/?x=1#frag"
        );
        assert_eq!(strip_domain("/already-relative/"), "/already-relative/");
    }
}
