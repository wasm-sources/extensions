use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn whole_text(el: ElementRef<'_>) -> String {
    let mut out = String::new();
    append_whole_text(el, &mut out);
    out
}

fn append_whole_text(el: ElementRef<'_>, out: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(text) => out.push_str(&text.text),
            Node::Element(_) => {
                if let Some(element) = ElementRef::wrap(child) {
                    append_whole_text(element, out);
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(html: &str) -> Html {
        Html::parse_fragment(html)
    }

    #[test]
    fn jsoup_text_normalizes_whitespace() {
        let doc = parse("<h3>\n   Romeria\n   Senki  \n</h3>");
        let sel = parse_selector("h3").unwrap();
        let el = doc.select(&sel).next().unwrap();
        assert_eq!(jsoup_text(el), "Romeria Senki");
    }

    #[test]
    fn whole_text_glues_all_descendant_text_without_spaces() {
        let doc = parse("<div>a<p>b</p>c</div>");
        let sel = parse_selector("div").unwrap();
        let el = doc.select(&sel).next().unwrap();
        assert_eq!(whole_text(el), "abc");
    }

    #[test]
    fn abs_url_resolves_against_the_response_url() {
        let base = Url::parse("https://keroscans.net/series?sort=popular&page=1").unwrap();
        let doc = parse("<img src=\"/media/a.webp\">");
        let sel = parse_selector("img").unwrap();
        let el = doc.select(&sel).next().unwrap();
        assert_eq!(
            abs_url(&base, el, "src"),
            "https://keroscans.net/media/a.webp"
        );
    }
}
