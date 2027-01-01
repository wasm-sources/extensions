use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn select_with_contains<'a>(
    doc: &'a Html,
    css: &str,
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    if let Some((base_css, rest)) = css.rsplit_once(":contains(")
        && let Some(needle) = rest.strip_suffix(')')
    {
        let selector = parse_selector(base_css)?;
        let needle_lower = needle.to_lowercase();
        return Ok(doc
            .select(&selector)
            .filter(|el| jsoup_text(*el).to_lowercase().contains(&needle_lower))
            .collect());
    }
    let selector = parse_selector(css)?;
    Ok(doc.select(&selector).collect())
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

pub(crate) fn resolve_abs_url(base: &Url, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.len() >= 7
        && (trimmed[..7].eq_ignore_ascii_case("http://")
            || (trimmed.len() >= 8 && trimmed[..8].eq_ignore_ascii_case("https://")))
    {
        return trimmed.to_owned();
    }
    if trimmed.starts_with("//") {
        return format!("{}:{trimmed}", base.scheme());
    }
    if trimmed.starts_with('/')
        && let Some(host) = base.host_str()
    {
        return match base.port() {
            Some(port) => format!("{}://{host}:{port}{trimmed}", base.scheme()),
            None => format!("{}://{host}{trimmed}", base.scheme()),
        };
    }
    base.join(trimmed).map_or_default(Into::into)
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    el.attr(attr)
        .map_or_else(String::new, |value| resolve_abs_url(base, value))
}

pub(crate) fn img_attr(base: &Url, el: ElementRef<'_>) -> String {
    if let Some(value) = el.attr("data-src") {
        resolve_abs_url(base, value)
    } else if let Some(value) = el.attr("data-lazy-src") {
        resolve_abs_url(base, value)
    } else if let Some(value) = el.attr("srcset") {
        let first = value.trim().split(' ').next().unwrap_or("");
        resolve_abs_url(base, first)
    } else if let Some(value) = el.attr("data-cfsrc") {
        resolve_abs_url(base, value)
    } else {
        abs_url(base, el, "src")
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

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(html: &str) -> Html {
        Html::parse_document(html)
    }

    #[test]
    fn resolve_abs_url_preserves_spaces_and_unicode() {
        let base = Url::parse("https://sayhentai.cx/").unwrap();
        assert_eq!(
            resolve_abs_url(&base, "https://sayhentai.cx/storage/a (1).jpg"),
            "https://sayhentai.cx/storage/a (1).jpg"
        );
        assert_eq!(
            resolve_abs_url(&base, "/storage/khế ước.jpg"),
            "https://sayhentai.cx/storage/khế ước.jpg"
        );
        assert_eq!(
            resolve_abs_url(&base, "//cdn.example.com/a.jpg"),
            "https://cdn.example.com/a.jpg"
        );
    }

    #[test]
    fn img_attr_prefers_lazy_attributes_and_splits_srcset() {
        let base = Url::parse("https://example.com/").unwrap();
        let html = doc(
            r#"<img data-src="/a.jpg" src="/b.jpg"><img srcset="/c.jpg 2x, /d.jpg 3x" src="/e.jpg">"#,
        );
        let sel = Selector::parse("img").unwrap();
        let imgs: Vec<_> = html.select(&sel).collect();
        assert_eq!(
            img_attr(&base, *imgs.first().unwrap()),
            "https://example.com/a.jpg"
        );
        assert_eq!(
            img_attr(&base, *imgs.get(1).unwrap()),
            "https://example.com/c.jpg"
        );
    }

    #[test]
    fn select_with_contains_filters_case_insensitively() {
        let html = doc(
            r#"<div id="slide-top"><div class="item">Alpha</div><div class="item">Zero</div></div>"#,
        );
        let matched = select_with_contains(&html, "#slide-top > .item:contains(a)").unwrap();
        assert_eq!(matched.len(), 1);
        assert_eq!(jsoup_text(*matched.first().unwrap()), "Alpha");
    }
}
