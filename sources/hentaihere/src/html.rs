use scraper::ElementRef;
use url::Url;

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => {
            base.join(value).map_or_else(|_| String::new(), Into::into)
        }
        _ => String::new(),
    }
}

pub(crate) fn attr_or_null(element: ElementRef<'_>, attr: &str) -> Option<String> {
    element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub(crate) fn text_or_null(element: ElementRef<'_>) -> Option<String> {
    Some(jsoup_text(element)).filter(|text| !text.is_empty())
}

pub(crate) fn next_element_sibling(element: ElementRef<'_>) -> Option<ElementRef<'_>> {
    element.next_siblings().find_map(ElementRef::wrap)
}

pub(crate) fn contains_text(element: ElementRef<'_>, needle: &str) -> bool {
    jsoup_text(element)
        .to_lowercase()
        .contains(&needle.to_lowercase())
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
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_val),
                bytes.get(index + 2).copied().and_then(hex_val),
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

fn hex_val(byte: u8) -> Option<u8> {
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
    use scraper::{Html, Selector};

    #[test]
    fn strip_domain_keeps_the_path() {
        assert_eq!(
            strip_domain("https://hentaihere.com/original/14159-sweet-guy"),
            "/original/14159-sweet-guy"
        );
    }

    #[test]
    fn text_is_whitespace_normalized() {
        let doc = Html::parse_fragment("<h3>  Sweet\n Guy </h3>");
        let selector = Selector::parse("h3").unwrap();
        let element = doc.select(&selector).next().unwrap();
        assert_eq!(jsoup_text(element), "Sweet Guy");
        assert_eq!(text_or_null(element).as_deref(), Some("Sweet Guy"));
    }

    #[test]
    fn next_element_sibling_skips_text_nodes() {
        let doc = Html::parse_fragment("<div><dt>A</dt> text <dd>B</dd></div>");
        let selector = Selector::parse("dt").unwrap();
        let dt = doc.select(&selector).next().unwrap();
        assert_eq!(
            next_element_sibling(dt).map(jsoup_text).as_deref(),
            Some("B")
        );
    }

    #[test]
    fn contains_text_is_case_insensitive() {
        use scraper::Html;

        let doc = Html::parse_fragment("<dt>Author</dt>");
        let selector = Selector::parse("dt").unwrap();
        let dt = doc.select(&selector).next().unwrap();
        assert!(!contains_text(dt, "artist"));
        assert!(contains_text(dt, "auth"));
    }
}
