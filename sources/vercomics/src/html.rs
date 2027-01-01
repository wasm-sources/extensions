use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw = el
        .text()
        .collect::<String>()
        .replace(['\u{200b}', '\u{ad}'], "");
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
        Some(value) if value.starts_with("http://") || value.starts_with("https://") => {
            value.to_owned()
        }
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = percent_encoding::percent_decode_str(parsed.path())
                .decode_utf8_lossy()
                .into_owned();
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

pub(crate) fn inside_noscript(el: ElementRef<'_>) -> bool {
    el.ancestors()
        .filter_map(ElementRef::wrap)
        .any(|ancestor| ancestor.value().name() == "noscript")
}

pub(crate) fn img_attr(base: &Url, el: ElementRef<'_>) -> Option<String> {
    if el.attr("data-src").is_some() {
        Some(abs_url(base, el, "data-src"))
    } else if el.attr("data-lazy-src").is_some() {
        Some(abs_url(base, el, "data-lazy-src"))
    } else if let Some(srcset) = el.attr("srcset") {
        srcset_image(base, srcset)
    } else if el.attr("data-cfsrc").is_some() {
        Some(abs_url(base, el, "data-cfsrc"))
    } else {
        Some(abs_url(base, el, "src"))
    }
}

pub(crate) fn srcset_image(base: &Url, srcset: &str) -> Option<String> {
    let trimmed = srcset.trim();
    if trimmed.is_empty() {
        return None;
    }
    let resolved = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_owned()
    } else {
        let mut parts = trimmed.splitn(2, ' ');
        let first = parts.next().unwrap_or_default();
        let first_resolved = base.join(first).map_or_default(String::from);
        match parts.next() {
            Some(rest) if !first_resolved.is_empty() => format!("{first_resolved} {rest}"),
            _ => first_resolved,
        }
    };
    resolved
        .split(' ')
        .filter(|candidate| is_http_url_token(candidate))
        .max()
        .map(str::to_owned)
}

fn is_http_url_token(token: &str) -> bool {
    let Some(rest) = token
        .strip_prefix("http://")
        .or_else(|| token.strip_prefix("https://"))
    else {
        return false;
    };
    let mut chars = rest.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if first.is_whitespace() || matches!(first, '/' | '$' | '.' | '?' | '#') {
        return false;
    }
    let Some(second) = chars.next() else {
        return false;
    };
    if matches!(second, '\n' | '\r' | '\u{0085}' | '\u{2028}' | '\u{2029}') {
        return false;
    }
    chars.all(|ch| !ch.is_whitespace())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://chochox.com/porno/page/1").unwrap()
    }

    #[test]
    fn img_attr_prefers_lazy_attributes_in_order() {
        let doc = Html::parse_document(
            r#"
            <img id="a" data-src="/a.jpg" data-lazy-src="/b.jpg" src="/c.jpg">
            <img id="b" data-lazy-src="/b.jpg" srcset="https://chochox.com/s.jpg 320w" src="/c.jpg">
            <img id="c" srcset="https://chochox.com/1-320.jpg 320w, https://chochox.com/2-640.jpg 640w" src="/c.jpg">
            <img id="d" data-cfsrc="/d.jpg" src="/c.jpg">
            <img id="e" src="/e.jpg">
            "#,
        );
        let b = base();
        let get = |id: &str| {
            let sel = Selector::parse(id).unwrap();
            img_attr(&b, doc.select(&sel).next().unwrap())
        };
        assert_eq!(get("#a").as_deref(), Some("https://chochox.com/a.jpg"));
        assert_eq!(get("#b").as_deref(), Some("https://chochox.com/b.jpg"));
        assert_eq!(get("#c").as_deref(), Some("https://chochox.com/2-640.jpg"));
        assert_eq!(get("#d").as_deref(), Some("https://chochox.com/d.jpg"));
        assert_eq!(get("#e").as_deref(), Some("https://chochox.com/e.jpg"));
    }

    #[test]
    fn srcset_picks_lexicographical_max_url() {
        let b = base();
        assert_eq!(
            srcset_image(
                &b,
                "https://a.com/img-100.jpg 100w, https://a.com/img-900.jpg 900w"
            )
            .as_deref(),
            Some("https://a.com/img-900.jpg")
        );
        assert_eq!(
            srcset_image(&b, "/img.jpg 100w").as_deref(),
            Some("https://chochox.com/img.jpg")
        );
        assert_eq!(srcset_image(&b, ""), None);
        assert_eq!(srcset_image(&b, "javascript:void(0) 100w"), None);
    }

    #[test]
    fn noscript_images_are_not_parsed_as_elements() {
        let doc = Html::parse_document(
            r#"<div><img id="live" src="/a.jpg"><noscript><img id="ns" src="/b.jpg"></noscript></div>"#,
        );
        let live = doc
            .select(&Selector::parse("#live").unwrap())
            .next()
            .unwrap();
        assert!(!inside_noscript(live));
        assert!(
            doc.select(&Selector::parse("#ns").unwrap())
                .next()
                .is_none()
        );
    }
}
