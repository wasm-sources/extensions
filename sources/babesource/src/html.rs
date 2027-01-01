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

pub(crate) fn abs_url_or_none(
    base: &Url,
    element: ElementRef<'_>,
    attribute: &str,
) -> Option<String> {
    let url = abs_url(base, element, attribute);
    (!url.is_empty()).then_some(url)
}

pub(crate) fn attr_or_none(element: ElementRef<'_>, attribute: &str) -> Option<String> {
    element
        .attr(attribute)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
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

    fn base() -> Result<Url, Box<dyn std::error::Error>> {
        Ok(Url::parse("https://babesource.com/galleries/page.html")?)
    }

    #[test]
    fn resolve_url_keeps_absolute_urls_untouched() {
        let base = base().expect("base url");
        assert_eq!(
            resolve_url(&base, "https://media.babesource.com/a b.jpg"),
            "https://media.babesource.com/a b.jpg"
        );
        assert_eq!(
            resolve_url(&base, "/galleries/x.html"),
            "https://babesource.com/galleries/x.html"
        );
        assert_eq!(resolve_url(&base, "  "), "");
    }

    #[test]
    fn strip_domain_keeps_the_path() {
        assert_eq!(
            strip_domain("https://babesource.com/galleries/sophia-leone-blacked-19111.html"),
            "/galleries/sophia-leone-blacked-19111.html"
        );
        assert_eq!(strip_domain("https://x.test/a/%20b?q=1#f"), "/a/ b?q=1#f");
    }

    #[test]
    fn jsoup_text_collapses_whitespace() {
        let doc = Html::parse_fragment("<div class=\"a\">  75%  <span>liked</span>\n</div>");
        let selector = parse_selector("div.a").expect("selector");
        let element = doc.select(&selector).next().expect("div.a");
        assert_eq!(jsoup_text(element), "75% liked");
    }
}
