use ext_common::api::SourceError;
use scraper::{ElementRef, Selector};
use url::Url;

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    normalise_whitespace(&raw)
}

fn normalise_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if is_invisible(ch) {
            continue;
        }
        if is_whitespace(ch) {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

fn is_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{a0}')
}

fn is_invisible(ch: char) -> bool {
    matches!(
        ch,
        '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}' | '\u{feff}'
    )
}

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => resolve(base, value),
        _ => String::new(),
    }
}

pub(crate) fn resolve(base: &Url, value: &str) -> String {
    let Ok(joined) = base.join(value) else {
        return String::new();
    };
    match explicit_port(value) {
        Some(port) if joined.port().is_none() => insert_port(&joined, port),
        _ => joined.into(),
    }
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn explicit_port(spec: &str) -> Option<u16> {
    let rest = match spec.split_once("://") {
        Some((_, rest)) => rest,
        None => spec.strip_prefix("//")?,
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    let (_, port) = host.rsplit_once(':')?;
    port.parse().ok()
}

fn insert_port(url: &Url, port: u16) -> String {
    let raw = url.as_str();
    let Some(authority_start) = raw.find("://") else {
        return raw.to_owned();
    };
    let start = authority_start + 3;
    let rest = raw.get(start..).unwrap_or_default();
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = rest.get(..end).unwrap_or_default();
    let tail = rest.get(end..).unwrap_or_default();
    format!(
        "{}{authority}:{port}{tail}",
        raw.get(..start).unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::Html;

    fn anchor(html: &str) -> Html {
        Html::parse_fragment(html)
    }

    #[test]
    fn jsoup_text_collapses_whitespace() {
        let doc = anchor("<a>  one\n\t two   three </a>");
        let link = Selector::parse("a").unwrap();
        let element = doc.select(&link).next().unwrap();
        assert_eq!(jsoup_text(element), "one two three");
    }

    #[test]
    fn jsoup_text_keeps_ideographic_spaces() {
        let doc = anchor("<a>図書館戦争　LOVE&amp;WAR</a>");
        let link = Selector::parse("a").unwrap();
        let element = doc.select(&link).next().unwrap();
        assert_eq!(jsoup_text(element), "図書館戦争　LOVE&WAR");
    }

    #[test]
    fn abs_url_keeps_an_explicit_default_port() {
        let base = Url::parse("https://manga-park.com/ranking?target=all").unwrap();
        let doc = anchor("<a href=\"https://manga-park.com:443/static/t/1$2.jpg?x=1\">t</a>");
        let link = Selector::parse("a").unwrap();
        let element = doc.select(&link).next().unwrap();
        assert_eq!(
            abs_url(&base, element, "href"),
            "https://manga-park.com:443/static/t/1$2.jpg?x=1"
        );
    }

    #[test]
    fn abs_url_resolves_relative_paths() {
        let base = Url::parse("https://manga-park.com/series").unwrap();
        let doc = anchor("<a href=\"/title/1319\">t</a>");
        let link = Selector::parse("a").unwrap();
        let element = doc.select(&link).next().unwrap();
        assert_eq!(
            abs_url(&base, element, "href"),
            "https://manga-park.com/title/1319"
        );
        assert_eq!(
            strip_domain("https://manga-park.com/title/1319"),
            "/title/1319"
        );
    }
}
