use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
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
    if let Ok(selector) = Selector::parse("base[href]")
        && let Some(base) = doc.select(&selector).next()
        && let Some(href) = base.attr("href").map(str::trim)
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

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    element
        .attr(attribute)
        .map_or_else(String::new, |value| resolve_url(base, value))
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

pub(crate) fn abs_url_without_domain(
    base: &Url,
    element: ElementRef<'_>,
    attribute: &str,
) -> String {
    strip_domain(&abs_url(base, element, attribute))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_value),
                bytes.get(index + 2).copied().and_then(hex_value),
            )
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_owned())
}

const fn hex_value(byte: u8) -> Option<u8> {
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
    fn jsoup_text_and_own_text_normalize_whitespace() -> Result<(), SourceError> {
        let doc = Html::parse_fragment(
            "<div class=\"a\">\n  3.7 / 5.0  <span> 542 reviews </span></div>",
        );
        let selector = parse_selector("div.a")?;
        let element = doc
            .select(&selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing div.a".to_owned()))?;
        assert_eq!(jsoup_text(element), "3.7 / 5.0 542 reviews");
        assert_eq!(own_text(element), "3.7 / 5.0");
        Ok(())
    }

    #[test]
    fn strip_domain_keeps_the_path() -> Result<(), SourceError> {
        let base = Url::parse("https://jestful.net/manga-list.html")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_fragment("<a href=\"/hwms-x.html\">x</a>");
        let selector = parse_selector("a")?;
        let element = doc
            .select(&selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing a".to_owned()))?;
        assert_eq!(
            abs_url_without_domain(&base, element, "href"),
            "/hwms-x.html"
        );
        assert_eq!(strip_domain("https://jestful.net/a?b=1#c"), "/a?b=1#c");
        Ok(())
    }
}
