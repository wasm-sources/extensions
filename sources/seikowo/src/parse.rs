use std::sync::LazyLock;

use regex::Regex;

static POPULAR_DATA: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?is)window\.__POPULAR_POST__[ \t\n\r\x0B\x0C]*=[ \t\n\r\x0B\x0C]*JSON\.stringify\(\{[ \t\n\r\x0B\x0C]*.*?data[ \t\n\r\x0B\x0C]*:[ \t\n\r\x0B\x0C]*\[(.*?)\][ \t\n\r\x0B\x0C]*\}\)",
    )
    .ok()
});

static POPULAR_ITEM: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r#"(?is)\{.*?title[ \t\n\r\x0B\x0C]*:[ \t\n\r\x0B\x0C]*"([^"]+)".*?url[ \t\n\r\x0B\x0C]*:[ \t\n\r\x0B\x0C]*"([^"]+)".*?featuredImage[ \t\n\r\x0B\x0C]*:[ \t\n\r\x0B\x0C]*"([^"]*)""#,
    )
    .ok()
});

static METADATA_SCRIPT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"(?is)<script[^>]+id=["']seikowo-metadata["'][^>]*>(.*?)</script>"#).ok()
});

static SECURE_PAYLOAD: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r#"(?is)<[^>]+id=["'](?:post-metadata-secure|seikowo-data-node)["'][^>]*>(.*?)</(?:script|div)>"#,
    )
    .ok()
});

static POST_ID: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)window\.__POSTS__[ \t\n\r\x0B\x0C]*=[ \t\n\r\x0B\x0C]*JSON\.stringify\(\{[ \t\n\r\x0B\x0C]*id:[ \t\n\r\x0B\x0C]*"([0-9]+)""#,
    )
    .ok()
});

static POST_ID_FALLBACK: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)'postId':[ \t\n\r\x0B\x0C]*'([0-9]+)'").ok());

static HTML_TAG: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"<[^>]*>").ok());

static WHITESPACE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[ \t\n\r\x0B\x0C]+").ok());

static GOOGLE_IMAGE_SIZE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)/s[0-9]+(?:-[a-z0-9]+)?/").ok());

static AUTO_CHAPTER_TITLE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:chương|chap|chapter)\s+\d+(?:\.\d+)?\.?$").ok());

pub(crate) fn popular_data(script: &str) -> String {
    POPULAR_DATA
        .as_ref()
        .and_then(|re| re.captures(script))
        .and_then(|captures| captures.get(1))
        .map_or_else(String::new, |group| group.as_str().to_owned())
}

pub(crate) fn popular_items(data: &str) -> Vec<(String, String, Option<String>)> {
    let Some(re) = POPULAR_ITEM.as_ref() else {
        return Vec::new();
    };
    re.captures_iter(data)
        .filter_map(|captures| {
            let title = captures.get(1)?.as_str().to_owned();
            let url = captures.get(2)?.as_str().to_owned();
            let thumbnail = captures
                .get(3)
                .map(|group| group.as_str().to_owned())
                .filter(|value| !value.trim().is_empty());
            Some((title, url, thumbnail))
        })
        .collect()
}

pub(crate) fn metadata_json(content: &str) -> Option<String> {
    METADATA_SCRIPT
        .as_ref()?
        .captures(content)?
        .get(1)
        .map(|group| group.as_str().to_owned())
}

pub(crate) fn secure_payload(content: &str) -> Option<String> {
    let raw = SECURE_PAYLOAD.as_ref()?.captures(content)?.get(1)?.as_str();
    let without_tags = HTML_TAG
        .as_ref()
        .map_or_else(|| raw.to_owned(), |re| re.replace_all(raw, "").into_owned());
    Some(WHITESPACE.as_ref().map_or_else(
        || without_tags.clone(),
        |re| re.replace_all(&without_tags, "").into_owned(),
    ))
}

pub(crate) fn post_id(body: &str) -> Option<String> {
    let capture = |regex: Option<&Regex>| {
        regex
            .and_then(|re| re.captures(body))
            .and_then(|captures| captures.get(1))
            .map(|group| group.as_str().to_owned())
    };
    capture(POST_ID.as_ref()).or_else(|| capture(POST_ID_FALLBACK.as_ref()))
}

pub(crate) fn high_resolution_image_url(url: &str) -> String {
    if !url.to_lowercase().contains("googleusercontent.com") {
        return url.to_owned();
    }
    let replaced = GOOGLE_IMAGE_SIZE.as_ref().map_or_else(
        || url.to_owned(),
        |re| re.replace_all(url, "/s3200-rw/").into_owned(),
    );
    if replaced != url {
        return replaced;
    }
    format!("{}/s3200-rw/", url.trim_end_matches('/'))
}

#[must_use]
pub(crate) fn format_chapter_number(number: f64) -> String {
    let text = number.to_string();
    text.strip_suffix(".0").unwrap_or(&text).to_owned()
}

#[must_use]
pub(crate) fn is_auto_chapter_title(title: &str) -> bool {
    AUTO_CHAPTER_TITLE
        .as_ref()
        .is_some_and(|re| re.is_match(title))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_chapter_numbers_without_a_trailing_zero() {
        assert_eq!(format_chapter_number(1.0), "1");
        assert_eq!(format_chapter_number(1.5), "1.5");
        assert_eq!(format_chapter_number(262.0), "262");
    }

    #[test]
    fn upgrades_google_image_sizes() {
        assert_eq!(
            high_resolution_image_url("https://lh3.googleusercontent.com/a/s72-c/b"),
            "https://lh3.googleusercontent.com/a/s3200-rw/b"
        );
        assert_eq!(
            high_resolution_image_url("https://lh3.googleusercontent.com/abc/"),
            "https://lh3.googleusercontent.com/abc/s3200-rw/"
        );
        assert_eq!(
            high_resolution_image_url("https://cdn.example.org/a.webp"),
            "https://cdn.example.org/a.webp"
        );
    }

    #[test]
    fn extracts_the_popular_slider() {
        let script = r#"window.__POPULAR_POST__ = JSON.stringify({
            title: "slider",
            data: [
              { title: "A", description: "x", url: "https://seikowo-app.blogspot.com/a.html", featuredImage: "https://img/a/" },
              { title: "B", url: "https://seikowo-app.blogspot.com/b.html", featuredImage: "" }
            ]
            })"#;
        let data = popular_data(script);
        let items = popular_items(&data);
        assert_eq!(items.len(), 2);
        assert_eq!(items.first().unwrap().0, "A");
        assert_eq!(
            items.first().unwrap().1,
            "https://seikowo-app.blogspot.com/a.html"
        );
        assert_eq!(items.get(1).unwrap().2, None);
    }

    #[test]
    fn reads_post_ids_from_both_patterns() {
        assert_eq!(
            post_id(r#"window.__POSTS__ = JSON.stringify({ id: "123", x: 1 })"#).as_deref(),
            Some("123")
        );
        assert_eq!(post_id("x 'postId': '456' y").as_deref(), Some("456"));
        assert_eq!(post_id("nothing"), None);
    }

    #[test]
    fn strips_markup_and_whitespace_from_secure_payloads() {
        assert_eq!(
            secure_payload(r#"<div id="seikowo-data-node"> <b>ab</b> c </div>"#).as_deref(),
            Some("abc")
        );
    }

    #[test]
    fn recognizes_auto_chapter_titles() {
        assert!(is_auto_chapter_title("Chương 12"));
        assert!(is_auto_chapter_title("chapter 12.5."));
        assert!(is_auto_chapter_title("CHAP 3"));
        assert!(!is_auto_chapter_title("Chương 12 - Khởi đầu"));
    }
}
