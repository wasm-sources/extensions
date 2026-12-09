use scraper::ElementRef;
use url::Url;

pub fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn elements_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements.map(jsoup_text).collect::<Vec<_>>().join(" ")
}

pub fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => {
            base.join(value).map_or_else(|_| String::new(), Into::into)
        }
        _ => String::new(),
    }
}

pub fn strip_domain(raw_url: &str) -> String {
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

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex_val(bytes[index + 1]), hex_val(bytes[index + 2]))
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_owned())
}

fn hex_val(byte: u8) -> Option<u8> {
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
    fn strip_domain_keeps_the_path() {
        assert_eq!(
            strip_domain("https://mangapill.com/manga/1/berserk"),
            "/manga/1/berserk"
        );
        assert_eq!(
            strip_domain("https://mangapill.com/search?q=a%20b"),
            "/search?q=a b"
        );
    }

    #[test]
    fn text_is_whitespace_normalized() {
        use scraper::Html;

        let doc = Html::parse_fragment("<div class='line-clamp-2'>  One\n  Piece  </div>");
        let selector = scraper::Selector::parse(".line-clamp-2").unwrap();
        let element = doc.select(&selector).next().unwrap();
        assert_eq!(jsoup_text(element), "One Piece");
    }
}
