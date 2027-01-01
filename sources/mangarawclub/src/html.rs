use ext_common::api::SourceError;
use scraper::{ElementRef, Node, Selector};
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

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => resolve(base, value),
        _ => String::new(),
    }
}

pub(crate) fn lazy_image_url(base: &Url, img: ElementRef<'_>) -> String {
    let data_src = abs_url(base, img, "data-src");
    if data_src.is_empty() {
        abs_url(base, img, "src")
    } else {
        data_src
    }
}

pub(crate) fn resolve(base: &Url, value: &str) -> String {
    if value.contains("://") {
        value.to_owned()
    } else {
        base.join(value).map_or_default(Into::into)
    }
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    let Some((_, rest)) = raw_url.split_once("://") else {
        return raw_url.to_owned();
    };
    match rest.find('/') {
        Some(index) => percent_decode(&rest[index..]),
        None => String::new(),
    }
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && bytes.get(index + 1).is_some_and(u8::is_ascii_hexdigit)
            && bytes.get(index + 2).is_some_and(u8::is_ascii_hexdigit)
            && let Ok(byte) = u8::from_str_radix(&raw[index + 1..index + 3], 16)
        {
            out.push(byte);
            index += 3;
        } else {
            out.push(byte);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_text_skips_child_elements() {
        let fragment =
            scraper::Html::parse_fragment("<strong class=\"t\">\n945-eng-li <b>x</b></strong>");
        let selector = Selector::parse("strong").unwrap();
        let element = fragment.select(&selector).next().unwrap();
        assert_eq!(own_text(element), "945-eng-li");
        assert_eq!(jsoup_text(element), "945-eng-li x");
    }

    #[test]
    fn strips_the_domain_and_decodes_the_path() {
        assert_eq!(
            strip_domain("https://www.mgeko.cc/manga/magic-emperor-mg1/"),
            "/manga/magic-emperor-mg1/"
        );
        assert_eq!(
            strip_domain("https://www.mgeko.cc/manga/a%20b/"),
            "/manga/a b/"
        );
    }

    #[test]
    fn resolves_relative_and_keeps_absolute_urls() {
        let base = Url::parse("https://www.mgeko.cc").unwrap();
        assert_eq!(
            resolve(&base, "/media/manga_covers/x.jpg"),
            "https://www.mgeko.cc/media/manga_covers/x.jpg"
        );
        assert_eq!(
            resolve(&base, "https://imgsrv5.com/x.jpg"),
            "https://imgsrv5.com/x.jpg"
        );
    }
}
