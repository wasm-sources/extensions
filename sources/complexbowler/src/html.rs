use ext_common::api::SourceError;
use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Selector};
use url::Url;

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn attr_or_none(element: ElementRef<'_>, attr: &str) -> Option<String> {
    element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            percent_decode_str(parsed.path())
                .decode_utf8_lossy()
                .into_owned()
        },
    )
}

pub(crate) fn host_of(url: &str) -> Option<String> {
    Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_domain_decodes_the_path() {
        assert_eq!(
            strip_domain("https://complexbowler.neocities.org/tsubasa/rsf109"),
            "/tsubasa/rsf109"
        );
        assert_eq!(
            strip_domain("https://complexbowler.neocities.org/a%20b"),
            "/a b"
        );
    }

    #[test]
    fn host_of_reads_the_host() {
        assert_eq!(
            host_of("https://complexbowler.neocities.org/x").as_deref(),
            Some("complexbowler.neocities.org")
        );
        assert_eq!(host_of("not a url"), None);
    }
}
