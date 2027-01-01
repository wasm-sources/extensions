use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Node};
use url::Url;

static MARKDOWN_INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static MARKDOWN_INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());
static MARKDOWN_BLOCK_START: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:>|#{1,6}(?:[ \t\r\n]|$)|[-+](?:[ \t\r\n]|$)|~{3}|[-=:|~][-=:|~ \t]*$)")
        .ok()
});
static MARKDOWN_ORDERED_LIST: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?m)^([0-9]{1,9})([.)])([ \t\r\n]|$)").ok());
static MARKDOWN_INNER_SPACE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\S)[ \t]{2,}").ok());
static MARKDOWN_LINE_BREAKS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n+").ok());
static MARKDOWN_BLANK_LINES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());

fn escape_markdown_syntax(input: &str) -> String {
    let s = MARKDOWN_INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |re| re.replace_all(input, "").into_owned(),
    );
    let s = MARKDOWN_INLINE
        .as_ref()
        .map_or_else(|| s.clone(), |re| re.replace_all(&s, r"\$0").into_owned());
    let s = MARKDOWN_BLOCK_START
        .as_ref()
        .map_or_else(|| s.clone(), |re| re.replace_all(&s, r"\$0").into_owned());
    MARKDOWN_ORDERED_LIST.as_ref().map_or_else(
        || s.clone(),
        |re| re.replace_all(&s, r"$1\$2$3").into_owned(),
    )
}

fn escape_backticks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    for (index, ch) in input.char_indices() {
        if ch == '`'
            && bytes
                .get(index + 1..)
                .is_some_and(|rest| rest.contains(&b'`'))
        {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn encode_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

pub(crate) fn element_to_markdown(element: ElementRef<'_>, base: &Url) -> String {
    let mut raw = String::new();
    append_children(&mut raw, element, false, base);
    let mut cleaned = String::with_capacity(raw.len());
    for (index, line) in raw.split('\n').enumerate() {
        if index > 0 {
            cleaned.push('\n');
        }
        let trimmed = line.trim_end_matches([' ', '\t']);
        let rest = trimmed.trim_start_matches([' ', '\t']);
        if keep_indent(rest) {
            cleaned.push_str(trimmed);
        } else {
            cleaned.push_str(rest);
        }
    }
    let cleaned = MARKDOWN_INNER_SPACE.as_ref().map_or_else(
        || cleaned.clone(),
        |re| re.replace_all(&cleaned, "$1 ").into_owned(),
    );
    let cleaned = MARKDOWN_BLANK_LINES.as_ref().map_or_else(
        || cleaned.clone(),
        |re| re.replace_all(&cleaned, "\n\n").into_owned(),
    );
    escape_backticks(cleaned.trim())
}

fn keep_indent(after_spaces: &str) -> bool {
    if after_spaces.starts_with("- ") {
        return true;
    }
    let digits = after_spaces.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && after_spaces[digits..].starts_with(". ")
}

fn normalise_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out
}

fn append_text(out: &mut String, text: &str) {
    if text.starts_with(' ') {
        out.push(' ');
    }
    out.push_str(&escape_markdown_syntax(text.trim_matches(' ')));
    if text.len() > 1 && text.ends_with(' ') {
        out.push(' ');
    }
}

fn append_children(out: &mut String, parent: ElementRef<'_>, bold: bool, base: &Url) {
    for child in parent.children() {
        match child.value() {
            Node::Text(text) => append_text(out, &normalise_whitespace(&text.text)),
            Node::Element(_) => {
                if let Some(element) = ElementRef::wrap(child) {
                    append_element(out, element, bold, base);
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

fn append_element(out: &mut String, element: ElementRef<'_>, bold: bool, base: &Url) {
    let tag = element.value().name();
    match tag {
        "br" => out.push('\n'),
        "b" | "strong" => append_emphasis(out, element, if bold { "" } else { "**" }, true, base),
        "i" | "em" => append_emphasis(out, element, "*", bold, base),
        "a" => append_link(out, element, bold, base),
        "ul" | "ol" => append_list(out, element, tag == "ol", bold, base),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            append_emphasis(out, element, if bold { "" } else { "**" }, true, base);
            out.push_str("\n\n");
        }
        _ if is_block_tag(tag) => {
            out.push_str("\n\n");
            append_children(out, element, bold, base);
            out.push_str("\n\n");
        }
        _ => append_children(out, element, bold, base),
    }
}

fn is_punctuation(ch: char) -> bool {
    !ch.is_alphanumeric() && !ch.is_whitespace()
}

fn split_edges(content: &str) -> (&str, &str, &str) {
    let lead = content.len() - content.trim_start().len();
    let trail = content.trim_end().len();
    (&content[..lead], content.trim(), &content[trail..])
}

fn append_emphasis(
    out: &mut String,
    element: ElementRef<'_>,
    marker: &str,
    bold: bool,
    base: &Url,
) {
    let mut content = String::new();
    append_children(&mut content, element, bold, base);
    let (lead, text, trail) = split_edges(&content);
    out.push_str(lead);
    if text.is_empty() {
        out.push_str(text);
        out.push_str(trail);
        return;
    }
    let after = element
        .next_sibling()
        .and_then(|sibling| match sibling.value() {
            Node::Text(text) => normalise_whitespace(&text.text).chars().next(),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        });
    let before = out.chars().last();
    let opens = !(before.is_some_and(char::is_alphanumeric)
        && text.chars().next().is_some_and(is_punctuation));
    let closes = !(after.is_some_and(char::is_alphanumeric)
        && text.chars().last().is_some_and(is_punctuation));
    if !text.contains('\n') && opens && closes {
        out.push_str(marker);
        out.push_str(text);
        out.push_str(marker);
    } else {
        out.push_str(text);
    }
    out.push_str(trail);
}

fn has_empty_path(href: &str) -> bool {
    let Some((_, rest)) = href.split_once("://") else {
        return false;
    };
    rest.find(['/', '?', '#'])
        .is_none_or(|end| rest.as_bytes().get(end) != Some(&b'/'))
}

fn jsoup_abs_url(base: &Url, href: &str) -> Option<String> {
    let joined = base.join(href).ok()?;
    if !has_empty_path(href) || joined.path() != "/" {
        return Some(joined.to_string());
    }
    let mut out = String::from(&joined[..url::Position::BeforePath]);
    if let Some(query) = joined.query() {
        out.push('?');
        out.push_str(query);
    }
    if let Some(fragment) = joined.fragment() {
        out.push('#');
        out.push_str(fragment);
    }
    Some(out)
}

fn append_link(out: &mut String, link: ElementRef<'_>, bold: bool, base: &Url) {
    let mut content = String::new();
    append_children(&mut content, link, bold, base);
    let (lead, text, trail) = split_edges(&content);
    out.push_str(lead);
    if text.is_empty() {
        out.push_str(text);
        out.push_str(trail);
        return;
    }
    let absolute = link
        .attr("href")
        .map(str::trim)
        .filter(|href| !href.is_empty())
        .and_then(|href| jsoup_abs_url(base, href))
        .unwrap_or_default();
    if !absolute.starts_with("http") || text.contains('\n') {
        out.push_str(text);
    } else {
        if out.ends_with('!') {
            out.pop();
            out.push_str("\\!");
        }
        out.push('[');
        out.push_str(text);
        out.push_str("](");
        out.push_str(&encode_markdown_url(&absolute));
        out.push(')');
    }
    out.push_str(trail);
}

fn append_list(out: &mut String, list: ElementRef<'_>, ordered: bool, bold: bool, base: &Url) {
    out.push_str("\n\n");
    for child in list.children() {
        if matches!(child.value(), Node::Element(element) if element.name() == "li") {
            continue;
        }
        match child.value() {
            Node::Text(text) => append_text(out, &normalise_whitespace(&text.text)),
            Node::Element(_) => {
                if let Some(element) = ElementRef::wrap(child) {
                    append_element(out, element, bold, base);
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
        out.push_str("\n\n");
    }
    let mut index = 0_usize;
    for child in list.children() {
        let Some(item) = ElementRef::wrap(child) else {
            continue;
        };
        if item.value().name() != "li" {
            continue;
        }
        let marker = if ordered {
            format!("{}. ", index + 1)
        } else {
            "- ".to_owned()
        };
        index += 1;
        let mut item_text = String::new();
        append_children(&mut item_text, item, bold, base);
        let replacement = format!("\n{}", " ".repeat(marker.len()));
        let text = MARKDOWN_LINE_BREAKS.as_ref().map_or_else(
            || item_text.trim().to_owned(),
            |re| {
                re.replace_all(item_text.trim(), replacement.as_str())
                    .into_owned()
            },
        );
        if !text.is_empty() {
            out.push_str(&marker);
            out.push_str(&text);
            out.push('\n');
        }
    }
    out.push('\n');
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "html"
            | "head"
            | "body"
            | "frameset"
            | "script"
            | "noscript"
            | "style"
            | "meta"
            | "link"
            | "title"
            | "frame"
            | "noframes"
            | "section"
            | "nav"
            | "aside"
            | "hgroup"
            | "header"
            | "footer"
            | "p"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "pre"
            | "div"
            | "blockquote"
            | "hr"
            | "address"
            | "figure"
            | "figcaption"
            | "form"
            | "fieldset"
            | "ins"
            | "del"
            | "dl"
            | "dt"
            | "dd"
            | "li"
            | "table"
            | "caption"
            | "thead"
            | "tfoot"
            | "tbody"
            | "colgroup"
            | "col"
            | "tr"
            | "th"
            | "td"
            | "video"
            | "audio"
            | "canvas"
            | "details"
            | "menu"
            | "plaintext"
            | "template"
            | "article"
            | "main"
            | "svg"
            | "math"
            | "center"
            | "dir"
            | "isindex"
            | "listing"
            | "xmp"
            | "marquee"
            | "dialog"
    )
}

#[cfg(test)]
mod tests {
    use scraper::Html;

    use super::*;

    fn markdown_of(html: &str) -> String {
        let fragment = Html::parse_fragment(html);
        let base = Url::parse("https://nettruyen.com.co").unwrap();
        element_to_markdown(fragment.root_element(), &base)
    }

    #[test]
    fn keeps_paragraphs_bold_and_links() {
        assert_eq!(markdown_of("<p>a</p><p>b</p>"), "a\n\nb");
        assert_eq!(markdown_of("<p><strong>Hi</strong></p>"), "**Hi**");
        assert_eq!(
            markdown_of("<p><a href=\"/x\">y</a></p>"),
            "[y](https://nettruyen.com.co/x)"
        );
    }

    #[test]
    fn collapses_source_indentation_and_inner_spaces() {
        assert_eq!(markdown_of("<div>\n   a  b\n</div>"), "a b");
        assert_eq!(markdown_of("<p>a<br>b</p>"), "a\nb");
    }
}
