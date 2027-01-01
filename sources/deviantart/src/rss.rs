use url::Url;

#[derive(Debug, Default)]
pub(crate) struct Item {
    pub title: String,
    pub link: String,
    pub credit: Option<String>,
    pub image: Option<String>,
    pub pub_date: Option<String>,
    pub is_video: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Feed {
    pub items: Vec<Item>,
    pub next: Option<String>,
}

struct Tag<'a> {
    name: &'a str,
    attrs: &'a str,
    is_close: bool,
    start: usize,
    open_end: usize,
}

fn scan_tags(xml: &str) -> Vec<Tag<'_>> {
    let bytes = xml.as_bytes();
    let mut tags = Vec::new();
    let mut index = 0;
    while let Some(offset) = xml[index..].find('<') {
        let start = index + offset;
        let rest = &xml[start..];
        let skip_to = |needle: &str| rest.find(needle).map(|end| start + end + needle.len());
        if rest.starts_with("<!--") {
            index = skip_to("-->").unwrap_or(bytes.len());
            continue;
        }
        if rest.starts_with("<![CDATA[") {
            index = skip_to("]]>").unwrap_or(bytes.len());
            continue;
        }
        if rest.starts_with("<?") {
            index = skip_to("?>").unwrap_or(bytes.len());
            continue;
        }
        if rest.starts_with("<!") {
            index = skip_to(">").unwrap_or(bytes.len());
            continue;
        }
        let Some(end_offset) = xml[start..].find('>') else {
            break;
        };
        let end = start + end_offset;
        let body = &xml[start + 1..end];
        let is_close = body.starts_with('/');
        let body = body.trim_start_matches('/');
        let body = body.strip_suffix('/').unwrap_or(body);
        let name_end = body
            .find(|ch: char| ch.is_whitespace())
            .unwrap_or(body.len());
        tags.push(Tag {
            name: &body[..name_end],
            attrs: body[name_end..].trim_end_matches('/'),
            is_close,
            start,
            open_end: end + 1,
        });
        index = end + 1;
    }
    tags
}

fn text_between(xml: &str, tags: &[Tag<'_>], index: usize, name: &str) -> Option<String> {
    let close = tags
        .iter()
        .skip(index + 1)
        .find(|tag| tag.name == name && tag.is_close)?;
    let raw = &xml[tags.get(index)?.open_end..close.start];
    Some(normalize(&unescape(raw)))
}

fn normalize(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(offset) = rest.find('&') {
        out.push_str(&rest[..offset]);
        rest = &rest[offset..];
        let Some(end) = rest.find(';') else {
            break;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| {
                    entity
                        .strip_prefix('#')
                        .and_then(|dec| dec.parse::<u32>().ok())
                })
                .and_then(char::from_u32),
        };
        if let Some(ch) = decoded {
            out.push(ch);
            rest = &rest[end + 1..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

fn attribute<'a>(attrs: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = attrs;
    loop {
        let trimmed = rest.trim_start();
        if trimmed.is_empty() {
            return None;
        }
        let key_end = trimmed
            .find(|ch: char| ch == '=' || ch.is_whitespace())
            .unwrap_or(trimmed.len());
        let key = &trimmed[..key_end];
        let after_key = trimmed[key_end..].trim_start();
        let Some(value) = after_key.strip_prefix('=') else {
            rest = after_key;
            continue;
        };
        let value = value.trim_start();
        let (raw, tail) = if let Some(quote @ ('"' | '\'')) = value.chars().next() {
            let inner = &value[1..];
            let end = inner.find(quote)?;
            (&inner[..end], &inner[end + 1..])
        } else {
            let end = value.find(char::is_whitespace).unwrap_or(value.len());
            (&value[..end], &value[end..])
        };
        if key == name {
            return Some(raw);
        }
        rest = tail;
    }
}

fn absolute(base: &Url, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    base.join(trimmed).map_or_default(Into::into)
}

fn image_url(base: &Url, tags: &[Tag<'_>], index: usize) -> Option<String> {
    let attrs = tags.get(index)?.attrs;
    if let Some(value) = attribute(attrs, "url") {
        return Some(absolute(base, &unescape(value)));
    }
    if let Some(value) = attribute(attrs, "src") {
        return Some(absolute(base, &unescape(value)));
    }
    attribute(attrs, "srcset").map(|value| {
        let first = unescape(value);
        let first = first
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_owned();
        absolute(base, &first)
    })
}

#[must_use]
pub(crate) fn parse(xml: &str, base: &Url) -> Feed {
    let tags = scan_tags(xml);
    let mut items = Vec::new();
    for (index, tag) in tags.iter().enumerate() {
        if tag.name != "item" || tag.is_close {
            continue;
        }
        let Some(close) = tags
            .iter()
            .skip(index + 1)
            .find(|candidate| candidate.name == "item" && candidate.is_close)
        else {
            break;
        };
        let inner = &xml[tag.open_end..close.start];
        let inner_tags = scan_tags(inner);
        let mut item = Item::default();
        for (position, inner_tag) in inner_tags.iter().enumerate() {
            if inner_tag.is_close {
                continue;
            }
            match inner_tag.name {
                "title" if item.title.is_empty() => {
                    item.title =
                        text_between(inner, &inner_tags, position, "title").unwrap_or_default();
                }
                "link" if item.link.is_empty() => {
                    item.link =
                        text_between(inner, &inner_tags, position, "link").unwrap_or_default();
                }
                "media:credit" if item.credit.is_none() => {
                    item.credit = text_between(inner, &inner_tags, position, "media:credit");
                }
                "media:content" if item.image.is_none() => {
                    item.image = image_url(base, &inner_tags, position);
                }
                "pubDate" if item.pub_date.is_none() => {
                    item.pub_date = text_between(inner, &inner_tags, position, "pubDate");
                }
                _ => {}
            }
        }
        item.is_video = item.image.is_none();
        items.push(item);
    }
    let next = tags
        .iter()
        .filter(|tag| tag.name == "atom:link" && !tag.is_close)
        .find(|tag| attribute(tag.attrs, "rel") == Some("next"))
        .map(|tag| {
            let href = attribute(tag.attrs, "href").map_or_else(String::new, unescape);
            absolute(base, &href)
        });
    Feed { items, next }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://backend.deviantart.com/rss.xml").unwrap()
    }

    #[test]
    fn reads_items_and_the_next_link() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
            <rss><channel><title>channel</title><link>https://www.deviantart.com</link>
            <item><title>A &amp; B</title><link>https://www.deviantart.com/me/art/A-12</link>
            <media:credit role="author">me</media:credit><media:content url="https://i/x.png" /></item>
            <item><title>Video</title><link>https://www.deviantart.com/me/art/V-13</link></item>
            <atom:link rel="self" href="https://backend.deviantart.com/rss.xml?type=deviation" />
            <atom:link rel="next" href="https://backend.deviantart.com/rss.xml?type=deviation&amp;offset=60" />
            </channel></rss>"#;
        let feed = parse(xml, &base());
        assert_eq!(feed.items.len(), 2);
        assert_eq!(feed.items.first().unwrap().title, "A & B");
        assert_eq!(
            feed.items.first().unwrap().link,
            "https://www.deviantart.com/me/art/A-12"
        );
        assert_eq!(feed.items.first().unwrap().credit.as_deref(), Some("me"));
        assert_eq!(
            feed.items.first().unwrap().image.as_deref(),
            Some("https://i/x.png")
        );
        assert!(!feed.items.first().unwrap().is_video);
        assert!(feed.items.get(1).unwrap().is_video);
        assert_eq!(feed.items.get(1).unwrap().credit, None);
        assert_eq!(
            feed.next.as_deref(),
            Some("https://backend.deviantart.com/rss.xml?type=deviation&offset=60")
        );
    }

    #[test]
    fn decodes_entities_and_reads_attributes() {
        assert_eq!(unescape("a &amp; b &#39;c&#x27;"), "a & b 'c'");
        assert_eq!(unescape("&unknown; &"), "&unknown; &");
        assert_eq!(
            attribute(r#" role="author" scheme="urn:ebu""#, "role"),
            Some("author")
        );
        assert_eq!(attribute(r#" role="author""#, "scheme"), None);
        assert_eq!(
            attribute(" url=https://i/x.png width=10", "width"),
            Some("10")
        );
    }

    #[test]
    fn ignores_comments_and_missing_items() {
        let feed = parse("<!-- <item></item> --><rss></rss>", &base());
        assert!(feed.items.is_empty());
        assert_eq!(feed.next, None);
    }
}
