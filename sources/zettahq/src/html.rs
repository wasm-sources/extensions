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

pub(crate) fn following_link_text(element: ElementRef<'_>) -> Option<String> {
    for sibling in element.next_siblings() {
        if let Node::Element(value) = sibling.value() {
            if value.name() != "a" {
                return None;
            }
            let link = ElementRef::wrap(sibling)?;
            return Some(jsoup_text(link));
        }
    }
    None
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
    fn following_link_text_reads_the_next_sibling() -> Result<(), SourceError> {
        let doc = Html::parse_fragment(
            "<center><strong>Autor:</strong> <a href=\"/autor/lbw/\">Lbw</a><strong> - Páginas:</strong></center>",
        );
        let selector = parse_selector("strong")?;
        let element = doc
            .select(&selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing strong".to_owned()))?;
        assert_eq!(following_link_text(element).as_deref(), Some("Lbw"));

        let second = doc.select(&selector).nth(1);
        assert_eq!(second.and_then(following_link_text), None);
        Ok(())
    }

    #[test]
    fn strip_domain_keeps_the_trailing_slash() {
        assert_eq!(
            strip_domain("https://zettahq.com/uninvited-visitor-late-at-night/"),
            "/uninvited-visitor-late-at-night/"
        );
        assert_eq!(
            strip_domain("https://zettahq.com/page/2?s=love"),
            "/page/2?s=love"
        );
    }
}
