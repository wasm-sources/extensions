use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn elements_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(String::from),
        _ => String::new(),
    }
}

pub(crate) fn img_src(element: ElementRef<'_>) -> String {
    for key in ["data-lazy-src", "data-src", "src"] {
        if let Some(value) = element.attr(key)
            && !value.is_empty()
        {
            return value.to_owned();
        }
    }
    String::new()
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

pub(crate) fn unescape_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    Html::parse_fragment(text).root_element().text().collect()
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
            out.push(high << 4 | low);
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
    use super::{img_src, strip_domain, unescape_entities};

    #[test]
    fn keeps_the_decoded_path_of_a_link() {
        assert_eq!(
            strip_domain("https://everia.club/2020/01/%e4%b8%89%e4%b8%8a/x/?a=1"),
            "/2020/01/三上/x/?a=1"
        );
        assert_eq!(strip_domain("not a url"), "not a url");
    }

    #[test]
    fn decodes_rendered_titles() {
        assert_eq!(unescape_entities("A &#8211; B &amp; C"), "A – B & C");
        assert_eq!(unescape_entities("plain"), "plain");
    }

    #[test]
    fn reads_the_lazy_image_source_first() {
        let document = scraper::Html::parse_fragment(
            r#"<img src="/a.jpg" data-src="/b.jpg" data-lazy-src="/c.jpg">"#,
        );
        let css = scraper::Selector::parse("img").expect("selector");
        let image = document.select(&css).next().expect("image");
        assert_eq!(img_src(image), "/c.jpg");
    }
}
