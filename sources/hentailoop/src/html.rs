use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

use ext_common::api::SourceError;

pub(crate) fn parse_html(response: &ext_common::Response) -> Html {
    Html::parse_document(&response.text())
}

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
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

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> Option<String> {
    let value = element.attr(attribute)?.trim();
    if value.is_empty() {
        return None;
    }
    base.join(value).ok().map(|url| url.to_string())
}

pub(crate) fn base_url(response: &ext_common::Response) -> Result<Url, SourceError> {
    Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn img_attr(base: &Url, element: ElementRef<'_>) -> Option<String> {
    if element
        .attr("data-src")
        .is_some_and(|value| !value.trim().is_empty())
    {
        return abs_url(base, element, "data-src");
    }
    if element
        .attr("src")
        .is_some_and(|value| !value.trim().is_empty())
    {
        return abs_url(base, element, "src");
    }
    None
}

#[cfg(test)]
mod tests {
    use url::Url;

    use super::{img_attr, jsoup_text, own_text, selector};

    #[test]
    fn jsoup_text_collapses_whitespace() {
        let document = scraper::Html::parse_document("<p>A\n  <b>B</b>\tC</p>");
        let paragraph = document.select(&selector("p").unwrap()).next().unwrap();
        assert_eq!(jsoup_text(paragraph), "A B C");
    }

    #[test]
    fn own_text_skips_child_elements_but_keeps_breaks() {
        let document = scraper::Html::parse_document("<div>A<span>9</span><br>B</div>");
        let title = document.select(&selector("div").unwrap()).next().unwrap();
        assert_eq!(own_text(title), "A B");
    }

    #[test]
    fn img_attr_prefers_data_src_and_resolves_it() {
        let base = Url::parse("https://hentailoop.com/manga/x/").unwrap();
        let document = scraper::Html::parse_document(
            r#"<img src="data:image/svg+xml,x" data-src="/a.jpg"><img src="//i0.example/b.jpg"><img src=" ">"#,
        );
        let image_selector = selector("img").unwrap();
        let mut images = document.select(&image_selector);
        assert_eq!(
            img_attr(&base, images.next().unwrap()).as_deref(),
            Some("https://hentailoop.com/a.jpg")
        );
        assert_eq!(
            img_attr(&base, images.next().unwrap()).as_deref(),
            Some("https://i0.example/b.jpg")
        );
        assert_eq!(img_attr(&base, images.next().unwrap()), None);
    }
}
