use ext_common::api::{SManga, SourceError};
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(selector) = Selector::parse("base[href]")
        && let Some(base) = doc.select(&selector).next()
        && let Some(href) = base.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

pub(crate) fn resolve_url(base: &Url, raw: &str) -> String {
    let value = raw.trim();
    if value.is_empty() {
        return String::new();
    }
    if (value.starts_with("http://") || value.starts_with("https://")) && Url::parse(value).is_ok()
    {
        return value.to_owned();
    }
    if value.starts_with("//") {
        let with_scheme = format!("{}:{value}", base.scheme());
        if Url::parse(&with_scheme).is_ok() {
            return with_scheme;
        }
    }
    base.join(value).map_or_default(Into::into)
}

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    element
        .attr(attribute)
        .map_or_else(String::new, |value| resolve_url(base, value))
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

pub(crate) fn abs_url_without_domain(
    base: &Url,
    element: ElementRef<'_>,
    attribute: &str,
) -> String {
    strip_domain(&abs_url(base, element, attribute))
}

pub(crate) fn background_url(element: ElementRef<'_>) -> Option<String> {
    let style = element.attr("style")?;
    let start = style.find("url('")? + "url('".len();
    let rest = style.get(start..)?;
    let end = rest.find("')")?;
    Some(rest.get(..end)?.to_owned())
}

pub(crate) fn card_manga(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link_selector = parse_selector("a")?;
    let title_selector = parse_selector(".series-title a")?;
    let lazy_selector = parse_selector(".lazy-bg")?;
    let ratio_selector = parse_selector(".img-in-ratio")?;

    let link = card
        .select(&link_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing a in a thumb card".to_owned()))?;
    let title = card
        .select(&title_selector)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing .series-title a".to_owned()))?;
    let thumbnail_url = card
        .select(&lazy_selector)
        .next()
        .and_then(|element| element.attr("data-bg").map(str::to_owned))
        .or_else(|| card.select(&ratio_selector).next().and_then(background_url));
    Ok(SManga {
        url: abs_url_without_domain(base, link, "href"),
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    })
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_value),
                bytes.get(index + 2).copied().and_then(hex_value),
            )
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_owned())
}

const fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_url_reads_the_style() -> Result<(), SourceError> {
        let doc = Html::parse_fragment(
            "<div class=\"content img-in-ratio\" style=\"background-image: url('https://manhwa18.com/a b.jpg')\"></div>",
        );
        let selector = parse_selector(".img-in-ratio")?;
        let element = doc
            .select(&selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing .img-in-ratio".to_owned()))?;
        assert_eq!(
            background_url(element),
            Some("https://manhwa18.com/a b.jpg".to_owned())
        );
        Ok(())
    }

    #[test]
    fn card_manga_reads_the_card() -> Result<(), SourceError> {
        let doc = Html::parse_fragment(
            "<div class=\"thumb-item-flow\">\
               <a href=\"/manga/x\"><div class=\"img-in-ratio lazy-bg\" data-bg=\"https://manhwa18.com/cover.jpg\"></div></a>\
               <div class=\"thumb_attr series-title\"><a href=\"/manga/x\">Secret class</a></div>\
             </div>",
        );
        let base = Url::parse("https://manhwa18.com/tim-kiem?sort=top&page=1")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let selector = parse_selector(".thumb-item-flow")?;
        let card = doc
            .select(&selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing card".to_owned()))?;
        let manga = card_manga(card, &base)?;
        assert_eq!(manga.url, "/manga/x");
        assert_eq!(manga.title.as_deref(), Some("Secret class"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://manhwa18.com/cover.jpg")
        );
        Ok(())
    }
}
