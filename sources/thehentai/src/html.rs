use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn select(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn base_url(document: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(base) = document.select(&sel).next()
        && let Some(href) = base.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> Option<String> {
    let value = el.attr(attr).map(str::trim).filter(|v| !v.is_empty())?;
    Some(resolve(base.as_str(), value))
}

fn scheme_end(value: &str) -> Option<usize> {
    let mut chars = value.char_indices();
    let (_, first) = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    for (index, ch) in chars {
        if ch == ':' {
            return Some(index);
        }
        if !(ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.')) {
            return None;
        }
    }
    None
}

fn origin_end(url: &str) -> usize {
    let Some(scheme) = scheme_end(url) else {
        return 0;
    };
    let after = scheme + 1;
    match url[after..].strip_prefix("//") {
        Some(rest) => after + 2 + rest.find(['/', '?', '#']).unwrap_or(rest.len()),
        None => after,
    }
}

fn remove_dot_segments(url: &str) -> String {
    let end = origin_end(url);
    let rest = &url[end..];
    let cut = rest.find(['?', '#']).unwrap_or(rest.len());
    let mut segments: Vec<&str> = Vec::new();
    for segment in rest[..cut].split('/') {
        match segment {
            "." => {}
            ".." => {
                if segments.len() > 1 {
                    segments.pop();
                }
            }
            other => segments.push(other),
        }
    }
    if rest[..cut].ends_with('/') && segments.last().is_some_and(|last| !last.is_empty()) {
        segments.push("");
    }
    format!("{}{}{}", &url[..end], segments.join("/"), &rest[cut..])
}

fn resolve(base: &str, rel: &str) -> String {
    if scheme_end(rel).is_some() {
        return rel.to_owned();
    }
    let base = base.split('#').next().unwrap_or(base);
    if rel.starts_with('#') {
        return format!("{base}{rel}");
    }
    if rel.starts_with('?') {
        let without_query = base.split('?').next().unwrap_or(base);
        return format!("{without_query}{rel}");
    }
    if let Some(rest) = rel.strip_prefix("//") {
        let scheme = base.split(':').next().unwrap_or("https");
        return remove_dot_segments(&format!("{scheme}://{rest}"));
    }
    let origin = &base[..origin_end(base)];
    if rel.starts_with('/') {
        return remove_dot_segments(&format!("{origin}{rel}"));
    }
    let path = base.split(['?', '#']).next().unwrap_or(base);
    let dir_end = path.rfind('/').unwrap_or(origin.len());
    if dir_end < origin.len() {
        return remove_dot_segments(&format!("{origin}/{rel}"));
    }
    remove_dot_segments(&format!("{}{rel}", &path[..=dir_end]))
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

pub(crate) fn has_class(el: ElementRef<'_>, name: &str) -> bool {
    el.value()
        .attr("class")
        .is_some_and(|classes| classes.split_ascii_whitespace().any(|class| class == name))
}
