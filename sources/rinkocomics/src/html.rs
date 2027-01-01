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

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(String::from),
        _ => String::new(),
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

#[must_use]
pub(crate) fn largest_image(el: ElementRef<'_>) -> Option<String> {
    let srcset = el.attr("srcset")?;
    srcset
        .split(", ")
        .max_by_key(|candidate| {
            candidate
                .rsplit_once(' ')
                .and_then(|(_, descriptor)| descriptor.strip_suffix('w'))
                .and_then(|width| width.parse::<i32>().ok())
                .unwrap_or(0)
        })
        .and_then(|best| best.split(' ').next())
        .map(str::to_owned)
}

#[must_use]
pub(crate) fn http_url(value: &str) -> Option<Url> {
    let url = Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

pub(crate) fn next_element_sibling(el: ElementRef<'_>) -> Option<ElementRef<'_>> {
    el.next_siblings().find_map(ElementRef::wrap)
}

pub(crate) fn document_info(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let terms = parse_selector("main dt")?;
    for term in doc.select(&terms) {
        if !own_text(term)
            .to_lowercase()
            .contains(&label.to_lowercase())
        {
            continue;
        }
        let Some(definition) = next_element_sibling(term) else {
            continue;
        };
        if definition.value().name() != "dd" {
            continue;
        }
        let text = jsoup_text(definition);
        if !text.is_empty() {
            return Ok(Some(text));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fragment(html: &str) -> Html {
        Html::parse_fragment(html)
    }

    #[test]
    fn largest_image_picks_the_widest_srcset_candidate() {
        let doc = fragment(
            "<img srcset=\"https://x/a-300.webp 300w, https://x/a-802.webp 802w, https://x/a.webp 1110w\">",
        );
        let selector = parse_selector("img").unwrap();
        let image = doc.select(&selector).next().unwrap();
        assert_eq!(largest_image(image).as_deref(), Some("https://x/a.webp"));
    }

    #[test]
    fn own_text_ignores_child_text() {
        let doc = fragment("<p>Also known as <span>hidden</span></p>");
        let selector = parse_selector("p").unwrap();
        let paragraph = doc.select(&selector).next().unwrap();
        assert_eq!(own_text(paragraph), "Also known as");
        assert_eq!(jsoup_text(paragraph), "Also known as hidden");
    }

    #[test]
    fn strip_domain_keeps_path_and_query() {
        assert_eq!(
            strip_domain("https://rinkocomics.com/comic/slug/?a=1"),
            "/comic/slug/?a=1"
        );
        assert_eq!(strip_domain("/chapter/slug/"), "/chapter/slug/");
    }
}
