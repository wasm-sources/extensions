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

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&sel).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn img_attr(base: &Url, el: ElementRef<'_>) -> String {
    if el.attr("data-src").is_some() {
        abs_url(base, el, "data-src")
    } else {
        abs_url(base, el, "src")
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

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        if byte == b'%'
            && let Some(hi) = bytes.get(i + 1).and_then(|&b| hex_val(b))
            && let Some(lo) = bytes.get(i + 2).and_then(|&b| hex_val(b))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(byte);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_owned())
}

const fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn without_size(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if let Some(end) = match_thumb_size(bytes, i) {
            out.push('.');
            i = end;
            continue;
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn match_thumb_size(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start).copied() != Some(b'-') {
        return None;
    }
    let mut pos = start + 1;
    let first_start = pos;
    while bytes.get(pos).is_some_and(u8::is_ascii_digit) {
        pos += 1;
    }
    if pos == first_start || bytes.get(pos).copied() != Some(b'x') {
        return None;
    }
    pos += 1;
    let second_start = pos;
    while bytes.get(pos).is_some_and(u8::is_ascii_digit) {
        pos += 1;
    }
    if pos == second_start || bytes.get(pos).copied() != Some(b'.') {
        return None;
    }
    Some(pos + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_size_strips_dimension_suffixes() {
        assert_eq!(
            without_size(
                "https://hentaitokyo.net/wp-content/uploads/2026/11/001-1-1-1-360x500.jpg"
            ),
            "https://hentaitokyo.net/wp-content/uploads/2026/11/001-1-1-1.jpg"
        );
        assert_eq!(
            without_size(
                "https://hentaitokyo.net/wp-content/uploads/2026/12/1-88-725x1024-1-360x500.jpg"
            ),
            "https://hentaitokyo.net/wp-content/uploads/2026/12/1-88-725x1024-1.jpg"
        );
        assert_eq!(
            without_size("https://hentaitokyo.net/wp-content/uploads/2026/11/01-2.jpg"),
            "https://hentaitokyo.net/wp-content/uploads/2026/11/01-2.jpg"
        );
        assert_eq!(without_size("-10x20.png"), ".png");
        assert_eq!(without_size("-x20.png"), "-x20.png");
    }

    #[test]
    fn img_attr_prefers_data_src_over_src() -> Result<(), Box<dyn std::error::Error>> {
        let doc = Html::parse_document(
            r#"<img id="a" data-src="/lazy.jpg" src="/placeholder.jpg"><img id="b" src="/real.jpg">"#,
        );
        let base = Url::parse("https://hentaitokyo.net/post/")?;
        let sel_a = Selector::parse("#a").map_err(|error| format!("{error}"))?;
        let sel_b = Selector::parse("#b").map_err(|error| format!("{error}"))?;
        let a = doc.select(&sel_a).next().ok_or("missing #a")?;
        let b = doc.select(&sel_b).next().ok_or("missing #b")?;
        assert_eq!(img_attr(&base, a), "https://hentaitokyo.net/lazy.jpg");
        assert_eq!(img_attr(&base, b), "https://hentaitokyo.net/real.jpg");
        Ok(())
    }

    #[test]
    fn strip_domain_keeps_path_query_and_fragment() {
        assert_eq!(
            strip_domain("https://hentaitokyo.net/slug/?x=1#top"),
            "/slug/?x=1#top"
        );
        assert_eq!(
            strip_domain("https://hentaitokyo.net/a-%e3%80%9c-b/"),
            "/a-〜-b/"
        );
        assert_eq!(strip_domain("/relative/path/"), "/relative/path/");
    }
}
