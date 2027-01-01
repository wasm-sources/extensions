use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split(is_html_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_html_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{c}')
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(t) => Some(t.text.as_ref()),
            Node::Element(e) if e.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split(is_html_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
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

pub(crate) fn abs_url_opt(base: &Url, el: ElementRef<'_>, attr: &str) -> Option<String> {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).ok().map(Into::into),
        _ => None,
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
    fn jsoup_text_collapses_whitespace_and_trims() {
        let document = doc("<p>  a \n b\tc  </p>");
        let sel = parse_selector("p").expect("selector");
        let el = document.select(&sel).next().expect("p");
        assert_eq!(jsoup_text(el), "a b c");
    }

    #[test]
    fn own_text_skips_child_elements() {
        let document = doc("<p>热血 少年 <span>连载</span></p>");
        let sel = parse_selector("p").expect("selector");
        let el = document.select(&sel).next().expect("p");
        assert_eq!(own_text(el), "热血 少年");
    }

    #[test]
    fn strip_domain_keeps_the_path_and_query() {
        assert_eq!(
            strip_domain("https://m.wmh1234.com/comic/13704.html"),
            "/comic/13704.html"
        );
        assert_eq!(
            strip_domain("https://reader.example/r/a?x=1#top"),
            "/r/a?x=1#top"
        );
        assert_eq!(strip_domain("/already/relative"), "/already/relative");
    }
}
