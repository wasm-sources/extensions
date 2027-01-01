use std::sync::LazyLock;

use regex::Regex;
use scraper::Html;

static PARAGRAPH_GAP: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s*\n\s*\n\s*").ok());

static LINE_BREAK: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?i)<br\s*/?>").ok());

pub(crate) fn whole_text(html: &str) -> String {
    let prepared = html.replace("\r\n", "&#13;&#10;").replace('\r', "&#13;");
    let prepared = LINE_BREAK.as_ref().map_or_else(
        || prepared.clone(),
        |re| re.replace_all(&prepared, "&#10;").into_owned(),
    );
    let fragment = Html::parse_fragment(&prepared);
    fragment.root_element().text().collect()
}

pub(crate) fn paragraph_gap(text: &str) -> String {
    PARAGRAPH_GAP
        .as_ref()
        .map_or_else(
            || text.to_owned(),
            |re| re.replace_all(text, "\n\n").into_owned(),
        )
        .trim()
        .to_owned()
}

pub(crate) fn resolve_image(base_url: &str, src: &str) -> String {
    if src.starts_with("http") {
        src.to_owned()
    } else if src.starts_with('/') {
        format!("{base_url}{src}")
    } else {
        format!("{base_url}/{src}")
    }
}

pub(crate) fn uppercase_first(value: &str) -> String {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    first.to_uppercase().collect::<String>() + chars.as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_block_text_without_extra_spaces() {
        let html =
            "<!-- wp:paragraph -->\r\n<p>one <strong>bold</strong> end</p>\r\n\r\n<p>two</p>";
        assert_eq!(paragraph_gap(&whole_text(html)), "one bold end\n\ntwo");
    }

    #[test]
    fn keeps_carriage_returns_inside_a_paragraph() {
        assert_eq!(whole_text("<p>a\r\nb</p>"), "a\r\nb");
        assert_eq!(
            whole_text("<p>a<br>b<br />c</p>"),
            "a
b
c"
        );
    }

    #[test]
    fn resolves_relative_and_absolute_images() {
        assert_eq!(
            resolve_image("https://x.com", "/c.jpg"),
            "https://x.com/c.jpg"
        );
        assert_eq!(
            resolve_image("https://x.com", "c.jpg"),
            "https://x.com/c.jpg"
        );
        assert_eq!(
            resolve_image("https://x.com", "https://y.com/c.jpg"),
            "https://y.com/c.jpg"
        );
    }

    #[test]
    fn uppercases_only_the_first_character() {
        assert_eq!(uppercase_first("manhua"), "Manhua");
        assert_eq!(uppercase_first(""), "");
    }
}
