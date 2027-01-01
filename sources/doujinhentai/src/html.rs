use ext_common::api::SourceError;
use scraper::{ElementRef, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn texts<'a>(els: impl Iterator<Item = ElementRef<'a>>) -> Vec<String> {
    els.map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect()
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => resolve(base, value),
        _ => String::new(),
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

pub(crate) fn absolute(base_url: &str, raw_url: &str) -> String {
    if raw_url.starts_with("http") {
        raw_url.to_owned()
    } else {
        format!("{base_url}{raw_url}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_the_domain_and_decodes_the_path() {
        assert_eq!(
            strip_domain("https://doujinhentai.net/manga-hentai/(C86) [X] Foo?x=1#top"),
            "/manga-hentai/(C86) [X] Foo?x=1#top"
        );
        assert_eq!(
            strip_domain("https://doujinhentai.net/manga-hentai/%5BX%5D%20Foo%2Bbar"),
            "/manga-hentai/[X] Foo+bar"
        );
        assert_eq!(strip_domain("/manga-hentai/foo"), "/manga-hentai/foo");
    }

    #[test]
    fn keeps_absolute_urls_verbatim_and_resolves_the_rest() {
        let base = Url::parse("https://doujinhentai.net/lista-manga-hentai").unwrap();
        assert_eq!(
            resolve(&base, "https://cdn.example/(C86) [X] Foo.jpg"),
            "https://cdn.example/(C86) [X] Foo.jpg"
        );
        assert_eq!(
            resolve(&base, "/a/b.jpg"),
            "https://doujinhentai.net/a/b.jpg"
        );
        assert_eq!(resolve(&base, "b.jpg"), "https://doujinhentai.net/b.jpg");
    }

    #[test]
    fn resolves_absolute_and_relative_urls() {
        assert_eq!(
            absolute("https://doujinhentai.net", "/manga-hentai/foo"),
            "https://doujinhentai.net/manga-hentai/foo"
        );
        assert_eq!(
            absolute("https://doujinhentai.net", "https://cdn.example/foo.jpg"),
            "https://cdn.example/foo.jpg"
        );
    }

    #[test]
    fn collapses_whitespace_like_jsoup() {
        let fragment = scraper::Html::parse_fragment("<div> a\n  b <span>c</span>\n</div>");
        let selector = Selector::parse("div").unwrap();
        let element = fragment.select(&selector).next().unwrap();
        assert_eq!(jsoup_text(element), "a b c");
    }
}
