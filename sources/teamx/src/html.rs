use ext_common::api::SourceError;
use scraper::{Element, ElementRef, Html, Selector};
use url::Url;

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn elements_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements.map(jsoup_text).collect::<Vec<_>>().join(" ")
}

pub(crate) fn parse(body: &str) -> Html {
    Html::parse_document(body)
}

pub(crate) fn base_url(html: &Html, response_url: &str) -> Result<Url, SourceError> {
    let href = selector("base[href]")
        .ok()
        .and_then(|sel| html.select(&sel).next())
        .and_then(|el| el.attr("href").map(str::to_owned));
    if let Some(href) = href
        && let Ok(base) = Url::parse(response_url)
        && let Ok(resolved) = base.join(href.trim())
    {
        return Ok(resolved);
    }
    Url::parse(response_url).map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn abs_attr(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    let Some(value) = el.attr(attr) else {
        return String::new();
    };
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    base.join(value).map_or_else(|_| String::new(), Into::into)
}

pub(crate) fn without_domain(base_url: &str, url: &str) -> String {
    url.strip_prefix(base_url)
        .map_or_else(|| url.to_owned(), str::to_owned)
}

pub(crate) fn first_child_matching<'a>(
    doc: &'a Html,
    css: &str,
    needle: &str,
) -> Option<ElementRef<'a>> {
    let sel = selector(css).ok()?;
    let needle = needle.to_lowercase();
    doc.select(&sel).find(|el| {
        el.prev_sibling_element().is_none() && jsoup_text(*el).to_lowercase().contains(&needle)
    })
}

pub(crate) fn following_small(el: ElementRef<'_>) -> Option<String> {
    el.next_sibling_element()
        .filter(|sibling| sibling.value().name() == "small")
        .map(jsoup_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(html: &str) -> Html {
        parse(html)
    }

    #[test]
    fn reads_the_value_after_a_labelled_first_child() {
        let html = r##"<div class="full-list-info"><small> الحالة: </small><small> <a href="#">متروك</a> </small></div>
                      <div class="full-list-info"><small> الرسام: </small><small> غير معروف </small></div>"##;
        let document = doc(html);
        let label = first_child_matching(&document, ".full-list-info > small", "الحالة").unwrap();
        assert_eq!(following_small(label).as_deref(), Some("متروك"));
        let label = first_child_matching(&document, ".full-list-info > small", "الرسام").unwrap();
        assert_eq!(following_small(label).as_deref(), Some("غير معروف"));
        assert!(first_child_matching(&document, ".full-list-info > small", "التصنيف").is_none());
    }

    #[test]
    fn joins_element_texts_with_spaces_like_jsoup() {
        let html = doc("<div class='review-content'>
<p> one </p>
<p>two</p>
</div>");
        let sel = selector(".review-content").unwrap();
        assert_eq!(elements_text(html.select(&sel)), "one two");
    }

    #[test]
    fn resolves_and_strips_the_domain() {
        let base = Url::parse("https://fareeqx.com/series").unwrap();
        let html = doc(r#"<a href="/series/fast-break">x</a>"#);
        let sel = selector("a").unwrap();
        let url = abs_attr(&base, html.select(&sel).next().unwrap(), "href");
        assert_eq!(url, "https://fareeqx.com/series/fast-break");
        assert_eq!(
            without_domain("https://fareeqx.com", &url),
            "/series/fast-break"
        );
    }
}
