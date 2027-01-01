use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "dd",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];

const DATA_TAGS: &[&str] = &["script", "style"];

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn append_normalised(out: &mut String, text: &str) {
    let mut last_was_white = false;
    let mut reached_non_white = false;
    let strip_leading = out.ends_with(char::is_whitespace);
    for ch in text.chars() {
        if ch.is_whitespace() {
            if (strip_leading && !reached_non_white) || last_was_white {
                continue;
            }
            out.push(' ');
            last_was_white = true;
        } else {
            out.push(ch);
            last_was_white = false;
            reached_non_white = true;
        }
    }
}

#[must_use]
pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let mut out = String::new();
    for node in el.descendants() {
        match node.value() {
            Node::Text(text) => {
                if !node.ancestors().any(|ancestor| {
                    matches!(ancestor.value(), Node::Element(e) if DATA_TAGS.contains(&e.name()))
                }) {
                    append_normalised(&mut out, &text.text);
                }
            }
            Node::Element(element)
                if !out.is_empty()
                    && (BLOCK_TAGS.contains(&element.name()) || element.name() == "br")
                    && !out.ends_with(char::is_whitespace) =>
            {
                out.push(' ');
            }
            Node::Document | Node::Fragment | Node::Doctype(_) | Node::Comment(_) | Node::Element(_) | Node::ProcessingInstruction(_) => {}
        }
    }
    out.trim().to_owned()
}

#[must_use]
pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    let Some(value) = el
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    if value.starts_with("http://") || value.starts_with("https://") {
        return value.to_owned();
    }
    base.join(value).map_or_else(|_| String::new(), Into::into)
}

pub(crate) fn base_url_of(response_url: &str) -> Result<Url, SourceError> {
    Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))
}

#[must_use]
pub(crate) fn text_of(el: Option<ElementRef<'_>>) -> Option<String> {
    el.map(jsoup_text)
}

#[must_use]
pub(crate) fn closest<'a>(el: ElementRef<'a>, selector: &Selector) -> Option<ElementRef<'a>> {
    el.ancestors()
        .filter_map(ElementRef::wrap)
        .find(|ancestor| selector.matches(ancestor))
}

#[must_use]
pub(crate) fn document_title(doc: &Html) -> String {
    match parse_selector("title") {
        Ok(selector) => doc
            .select(&selector)
            .next()
            .map_or_else(String::new, jsoup_text),
        Err(_) => String::new(),
    }
}

#[must_use]
pub(crate) fn without_domain(raw: &str) -> String {
    let Ok(url) = Url::parse(raw) else {
        return raw.to_owned();
    };
    let mut out = decode_percent(url.path());
    if let Some(query) = url.query() {
        out.push('?');
        out.push_str(query);
    }
    out
}

fn decode_percent(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_value),
                bytes.get(index + 2).copied().and_then(hex_value),
            )
        {
            out.push(high * 16 + low);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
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

    fn element<'a>(doc: &'a Html, css: &str) -> ElementRef<'a> {
        let selector = parse_selector(css).unwrap();
        doc.root_element().select(&selector).next().unwrap()
    }

    #[test]
    fn text_joins_breaks_and_blocks_with_spaces() {
        let doc = Html::parse_fragment("<div><h5>a<br>-b</h5><p>c</p></div>");
        assert_eq!(jsoup_text(element(&doc, "div")), "a -b c");
    }

    #[test]
    fn closest_finds_the_wrapping_element() {
        let doc = Html::parse_fragment("<div class='w'><span><b id='x'>y</b></span></div>");
        let selector = parse_selector("div.w").unwrap();
        let found = closest(element(&doc, "#x"), &selector).unwrap();
        assert_eq!(found.value().attr("class"), Some("w"));
    }

    #[test]
    fn titles_come_from_the_title_element() {
        let doc = Html::parse_document("<html><head><title> 404 Not Found </title></head></html>");
        assert_eq!(document_title(&doc), "404 Not Found");
    }

    #[test]
    fn without_domain_keeps_the_decoded_path() {
        assert_eq!(
            without_domain("https://digimon.net/digimon_comicaward2023/comic_01/"),
            "/digimon_comicaward2023/comic_01/"
        );
        assert_eq!(
            without_domain("https://digimon.net/a%20b/?x=1"),
            "/a b/?x=1"
        );
    }
}
