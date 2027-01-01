use ext_common::api::{Page, SChapter, SourceError};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn last_chapter(doc: &Html) -> Result<i32, SourceError> {
    let last_sel = parse_selector("img[title=Last]")?;
    if let Some(link) = doc
        .select(&last_sel)
        .next()
        .and_then(|img| img.parent().and_then(ElementRef::wrap))
        .and_then(|parent| parent.attr("href").and_then(number_after_equals))
    {
        return Ok(link);
    }
    let jump_sel = parse_selector("input[title='Jump to number']")?;
    if let Some(value) = doc.select(&jump_sel).next().and_then(|input| {
        input
            .attr("value")
            .and_then(|value| value.trim().parse().ok())
    }) {
        return Ok(value);
    }
    let back_sel = parse_selector("img[title='Back one']")?;
    if let Some(previous) = doc
        .select(&back_sel)
        .next()
        .and_then(|img| img.parent().and_then(ElementRef::wrap))
        .and_then(|parent| parent.attr("href").and_then(number_after_equals))
    {
        return Ok(previous + 1);
    }
    Ok(1)
}

fn number_after_equals(href: &str) -> Option<i32> {
    href.split_once('=')
        .map_or(href, |(_, number)| number)
        .parse()
        .ok()
}

pub(crate) fn chapter_list(manga_url: &str, last: i32) -> Vec<SChapter> {
    (1..=last)
        .rev()
        .map(|number| SChapter {
            url: format!("{manga_url}?s={number}"),
            name: format!("Chapter - {number}"),
            chapter_number: number.to_string().parse().unwrap_or(-1.0),
            date_upload: 0,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        })
        .collect()
}

pub(crate) fn parse_image_page(
    doc: &Html,
    base: &Url,
    url: &str,
) -> Result<Vec<Page>, SourceError> {
    let image = if url.contains("sequentialart") {
        select_image(doc, base, ".w3-image")?
    } else if url.contains("battlebunnies") || url.contains("spiderandscorpion") {
        select_image(doc, base, "#strip")?
    } else {
        return Err(SourceError::Other("Could not find the image".to_owned()));
    };
    Ok(vec![Page {
        index: 0,
        url: String::new(),
        image_url: Some(image),
        music_key: None,
    }])
}

fn select_image(doc: &Html, base: &Url, css: &str) -> Result<String, SourceError> {
    let selector = parse_selector(css)?;
    doc.select(&selector).next().map_or_else(
        || Err(SourceError::Other(format!("missing {css}"))),
        |element| Ok(abs_url(base, element, "src")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(html: &str) -> Html {
        Html::parse_document(html)
    }

    #[test]
    fn last_chapter_prefers_the_last_link_over_the_jump_box() {
        let doc = parse(
            r#"<a href="?s=42"><img title="Last" src="last.gif"></a>
               <input title="Jump to number" value="41">"#,
        );
        assert_eq!(last_chapter(&doc).unwrap(), 42);
    }

    #[test]
    fn last_chapter_falls_back_to_the_jump_box_and_back_link() {
        let doc = parse(r#"<input title="Jump to number" value="1290">"#);
        assert_eq!(last_chapter(&doc).unwrap(), 1290);

        let doc = parse(r#"<a href="?s=9"><img title="Back one" src="back.gif"></a>"#);
        assert_eq!(last_chapter(&doc).unwrap(), 10);

        let doc = parse("<p>nothing</p>");
        assert_eq!(last_chapter(&doc).unwrap(), 1);
    }

    #[test]
    fn chapter_list_counts_down_from_the_last_chapter() {
        let chapters = chapter_list("/sequentialart.php", 3);
        assert_eq!(chapters.len(), 3);
        assert_eq!(chapters.first().unwrap().url, "/sequentialart.php?s=3");
        assert_eq!(chapters.first().unwrap().name, "Chapter - 3");
        assert_eq!(chapters.get(2).unwrap().chapter_number, 1.0);
        assert_eq!(chapters.get(2).unwrap().date_upload, 0);
    }

    #[test]
    fn image_pages_pick_the_selector_for_the_comic() {
        let base = Url::parse("https://www.example.com/page.php?s=1").unwrap();
        let doc = parse(r#"<img class="w3-image" src="/pages/1.jpg">"#);
        let pages =
            parse_image_page(&doc, &base, "https://www.example.com/sequentialart.php?s=1").unwrap();
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://www.example.com/pages/1.jpg")
        );
        assert!(parse_image_page(&doc, &base, "https://www.example.com/other.php").is_err());
    }
}
