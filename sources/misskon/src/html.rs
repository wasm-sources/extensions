use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn elements_text<'a>(els: impl Iterator<Item = ElementRef<'a>>) -> String {
    els.map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn document_base(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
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

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attribute: &str) -> String {
    match el.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => resolve_url(base, value),
        _ => String::new(),
    }
}

fn resolve_url(base: &Url, value: &str) -> String {
    if Url::parse(value).is_ok() {
        return value.to_owned();
    }
    if let Some(rest) = value.strip_prefix("//") {
        return format!("{}://{rest}", base.scheme());
    }
    base.join(value).map_or_default(Into::into)
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = decode(parsed.path());
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(&decode(query));
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(&decode(fragment));
            }
            out
        },
    )
}

fn decode(value: &str) -> String {
    percent_encoding::percent_decode_str(value)
        .decode_utf8_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_the_scheme_and_host() {
        assert_eq!(
            strip_domain("https://misskon.com/122799-photos/"),
            "/122799-photos/"
        );
        assert_eq!(
            strip_domain("https://misskon.com/legbaby-vol-013-ruo-xi-%e8%8b%a5%e5%85%ae/"),
            "/legbaby-vol-013-ruo-xi-\u{82e5}\u{516e}/"
        );
        assert_eq!(strip_domain("/already/relative"), "/already/relative");
    }

    #[test]
    fn resolves_urls_against_the_base() {
        let base = Url::parse("https://misskon.com/122799/").unwrap();
        let html = Html::parse_document(
            "<img srcset=\"/a.webp 600w, /b.webp 310w\" data-src=\"https://misskon.com/x.webp\">",
        );
        let selector = Selector::parse("img").unwrap();
        let image = html.select(&selector).next().unwrap();
        assert_eq!(
            abs_url(&base, image, "data-src"),
            "https://misskon.com/x.webp"
        );
    }
}
