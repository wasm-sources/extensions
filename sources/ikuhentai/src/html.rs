use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn elements_text<'a>(elements: impl IntoIterator<Item = ElementRef<'a>>) -> String {
    let texts: Vec<String> = elements
        .into_iter()
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect();
    texts.join(" ")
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

pub(crate) fn lazy_url(base: &Url, element: ElementRef<'_>) -> String {
    let lazy = abs_url(base, element, "data-lazy-src");
    if lazy.is_empty() {
        abs_url(base, element, "src")
    } else {
        lazy
    }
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
    fn lazy_url_prefers_the_lazy_attribute() -> Result<(), SourceError> {
        let doc = Html::parse_fragment(
            "<img src=\"/a.jpg\" data-lazy-src=\"/b.jpg\"><img src=\"/c.jpg\">",
        );
        let selector = parse_selector("img")?;
        let base = Url::parse("https://ikuhentai.net/")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut images = doc.select(&selector);
        let first = images
            .next()
            .ok_or_else(|| SourceError::Other("missing img".to_owned()))?;
        let second = images
            .next()
            .ok_or_else(|| SourceError::Other("missing img".to_owned()))?;
        assert_eq!(lazy_url(&base, first), "https://ikuhentai.net/b.jpg");
        assert_eq!(lazy_url(&base, second), "https://ikuhentai.net/c.jpg");
        Ok(())
    }

    #[test]
    fn strip_domain_decodes_the_path_and_keeps_the_query() {
        assert_eq!(
            strip_domain("https://ikuhentai.net/mangas-hentai/x/leer/?style=list"),
            "/mangas-hentai/x/leer/?style=list"
        );
        assert_eq!(
            strip_domain(
                "https://ikuhentai.net/mangas-hentai/en-cualquier-lugar-%e2%9d%a4-a-cualquier-hora/"
            ),
            "/mangas-hentai/en-cualquier-lugar-❤-a-cualquier-hora/"
        );
    }
}
