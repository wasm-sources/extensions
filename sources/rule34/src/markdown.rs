use scraper::{ElementRef, Html, Node};
use url::Url;

const INLINE: &[char] = &['\\', '*', '_', '[', ']', '<'];
const SETEXT: &[char] = &['-', '=', ':', '|', '~'];
const BLOCKS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "div",
    "dl",
    "dd",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "header",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];

pub(crate) struct MarkdownBuilder {
    sections: Vec<String>,
    last_is_inline: bool,
    last_is_rating: bool,
}

impl MarkdownBuilder {
    pub(crate) fn new() -> Self {
        Self {
            sections: Vec::new(),
            last_is_inline: false,
            last_is_rating: false,
        }
    }

    fn add(mut self, section: Option<String>) -> Self {
        let Some(section) = section.filter(|section| !is_blank(section)) else {
            return self;
        };
        self.sections.push(section);
        self.last_is_inline = false;
        self.last_is_rating = false;
        self
    }

    fn add_inline(mut self, text: Option<String>) -> Self {
        let Some(text) = text.filter(|text| !is_blank(text)) else {
            return self;
        };
        if self.last_is_rating {
            if let Some(last) = self.sections.last_mut() {
                last.push('\n');
                last.push_str(&text);
            }
        } else if self.last_is_inline {
            if let Some(last) = self.sections.last_mut() {
                last.push_str(" · ");
                last.push_str(&text);
            }
        } else {
            self.sections.push(text);
        }
        self.last_is_inline = true;
        self.last_is_rating = false;
        self
    }

    #[must_use]
    pub(crate) fn info(self, fact: Option<&str>) -> Self {
        self.add_inline(fact.map(|fact| escape_markdown(fact.trim())))
    }

    #[must_use]
    pub(crate) fn field(self, label: &str, value: Option<&str>) -> Self {
        self.add_inline(value.and_then(non_empty).map(|value| {
            format!(
                "**{}:** {}",
                escape_markdown(label),
                escape_markdown(value.trim())
            )
        }))
    }

    #[must_use]
    pub(crate) fn links(self, links: &[(String, Option<String>)], label: &str) -> Self {
        let items: Vec<String> = links
            .iter()
            .filter_map(|(text, url)| {
                let url = url.as_deref()?.trim();
                if url.is_empty() {
                    return None;
                }
                Some(format!(
                    "- [{}]({})",
                    escape_markdown(text),
                    encode_markdown_url(url)
                ))
            })
            .collect();
        if items.is_empty() {
            return self;
        }
        self.add(Some(format!(
            "**{}:**\n{}",
            escape_markdown(label),
            items.join("\n")
        )))
    }

    #[must_use]
    pub(crate) fn build(self) -> Option<String> {
        let joined = self.sections.join("\n\n");
        if joined.is_empty() {
            None
        } else {
            Some(joined)
        }
    }
}

fn non_empty(value: &str) -> Option<&str> {
    if value.trim().is_empty() {
        None
    } else {
        Some(value)
    }
}

fn is_blank(text: &str) -> bool {
    text.trim().is_empty()
}

pub(crate) fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(&escape_line(line));
    }
    escape_paired_backticks(&out)
}

fn escape_line(line: &str) -> String {
    let stripped = line.trim_start_matches([' ', '\t']);
    escape_block_start(&escape_inline(stripped))
}

fn escape_inline(text: &str) -> String {
    text.chars()
        .fold(String::with_capacity(text.len()), |mut out, c| {
            if INLINE.contains(&c) {
                out.push('\\');
            }
            out.push(c);
            out
        })
}

fn escape_block_start(line: &str) -> String {
    if line.starts_with('>') || line.starts_with("~~~") || is_setext_line(line) {
        return format!("\\{line}");
    }
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) && starts_a_new_block(&line[hashes..]) {
        return format!("\\{line}");
    }
    if let Some(rest) = line.strip_prefix(['-', '+'])
        && starts_a_new_block(rest)
    {
        return format!("\\{line}");
    }
    escape_ordered_marker(line).unwrap_or_else(|| line.to_owned())
}

fn starts_a_new_block(rest: &str) -> bool {
    rest.chars().next().is_none_or(char::is_whitespace)
}

fn is_setext_line(line: &str) -> bool {
    line.starts_with(SETEXT)
        && line
            .chars()
            .all(|c| SETEXT.contains(&c) || c == ' ' || c == '\t')
}

fn escape_ordered_marker(line: &str) -> Option<String> {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return None;
    }
    let rest = &line[digits..];
    let punctuation = rest.chars().next()?;
    if punctuation != '.' && punctuation != ')' || !starts_a_new_block(&rest[1..]) {
        return None;
    }
    Some(format!("{}\\{}", &line[..digits], rest))
}

fn escape_paired_backticks(text: &str) -> String {
    let total = text.matches('`').count();
    if total < 2 {
        return text.to_owned();
    }
    let mut seen = 0;
    let mut out = String::with_capacity(text.len() + total);
    for c in text.chars() {
        if c == '`' {
            seen += 1;
            if seen < total {
                out.push('\\');
            }
        }
        out.push(c);
    }
    out
}

fn encode_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

pub(crate) fn to_markdown(
    document: &Html,
    css: &str,
    base: &Url,
) -> Result<Option<String>, String> {
    let selector = scraper::Selector::parse(css).map_err(|error| format!("{error:?}"))?;
    let Some(element) = document.select(&selector).next() else {
        return Ok(None);
    };
    let mut out = String::new();
    append_children(element, base, &mut out);
    let text = normalize_markdown(&out);
    if text.is_empty() {
        Ok(None)
    } else {
        Ok(Some(text))
    }
}

fn append_children(element: ElementRef<'_>, base: &Url, out: &mut String) {
    for child in element.children() {
        match child.value() {
            Node::Text(text) => append_text(&text.text, out),
            Node::Element(_) => {
                if let Some(element) = ElementRef::wrap(child) {
                    append_element(element, base, out);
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

fn append_element(element: ElementRef<'_>, base: &Url, out: &mut String) {
    let name = element.value().name();
    match name {
        "br" => out.push('\n'),
        "b" | "strong" => append_emphasis(element, base, out, "**"),
        "i" | "em" => append_emphasis(element, base, out, "*"),
        "a" => append_link(element, base, out),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            append_emphasis(element, base, out, "**");
            out.push_str("\n\n");
        }
        _ if BLOCKS.contains(&name) => {
            out.push_str("\n\n");
            append_children(element, base, out);
            out.push_str("\n\n");
        }
        _ => append_children(element, base, out),
    }
}

fn append_emphasis(element: ElementRef<'_>, base: &Url, out: &mut String, marker: &str) {
    let mut content = String::new();
    append_children(element, base, &mut content);
    let text = content.trim();
    if text.is_empty() || text.contains('\n') {
        out.push_str(&content);
        return;
    }
    out.push_str(&content[..content.len() - content.trim_start().len()]);
    out.push_str(marker);
    out.push_str(text);
    out.push_str(marker);
    out.push_str(&content[content.trim_end().len()..]);
}

fn append_link(element: ElementRef<'_>, base: &Url, out: &mut String) {
    let mut content = String::new();
    append_children(element, base, &mut content);
    let text = content.trim();
    let href = element
        .attr("href")
        .and_then(|href| base.join(href.trim()).ok())
        .map_or_default(|url| url.to_string());
    if text.is_empty() || !href.starts_with("http") || text.contains('\n') {
        out.push_str(&content);
        return;
    }
    out.push('[');
    out.push_str(text);
    out.push_str("](");
    out.push_str(&encode_markdown_url(&href));
    out.push(')');
}

fn append_text(text: &str, out: &mut String) {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        if text.starts_with([' ', '\t', '\n']) && !out.is_empty() {
            out.push(' ');
        }
        return;
    }
    if text.starts_with([' ', '\t', '\n']) && !out.ends_with([' ', '\n']) {
        out.push(' ');
    }
    out.push_str(&escape_inline(&collapsed));
    if text.ends_with([' ', '\t', '\n']) {
        out.push(' ');
    }
}

fn normalize_markdown(text: &str) -> String {
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| line.trim_end().to_owned())
        .collect();
    let collapsed = collapse_newlines(&collapse_spaces_each(&lines));
    collapsed.trim().to_owned()
}

fn collapse_spaces_each(lines: &[String]) -> String {
    let mut out = String::new();
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let mut previous_space = false;
        for c in line.chars() {
            if c == ' ' || c == '\t' {
                if !previous_space {
                    out.push(' ');
                }
                previous_space = true;
            } else {
                out.push(c);
                previous_space = false;
            }
        }
    }
    out
}

fn collapse_newlines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut newlines = 0;
    for c in text.chars() {
        if c == '\n' {
            newlines += 1;
            if newlines <= 2 {
                out.push(c);
            }
        } else {
            newlines = 0;
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_syntax_is_escaped() {
        assert_eq!(escape_markdown("*bold* [link]"), "\\*bold\\* \\[link\\]");
        assert_eq!(escape_markdown("# Heading"), "\\# Heading");
        assert_eq!(escape_markdown("- item"), "\\- item");
        assert_eq!(escape_markdown("a `b` c `d"), "a \\`b\\` c `d");
    }

    #[test]
    fn fields_share_one_line_with_the_info() {
        let description = MarkdownBuilder::new()
            .info(Some("Rating: Explicit"))
            .field("Score", Some("80583"))
            .field("Size", Some("841x677"))
            .field("Uploader", Some(" onabis "))
            .field("Title", None)
            .build();
        assert_eq!(
            description.as_deref(),
            Some("Rating: Explicit · **Score:** 80583 · **Size:** 841x677 · **Uploader:** onabis")
        );
    }

    #[test]
    fn a_missing_info_leaves_the_field_first() {
        let description = MarkdownBuilder::new()
            .info(None)
            .field("Score", Some("1"))
            .links(&[], "Links")
            .build();
        assert_eq!(description.as_deref(), Some("**Score:** 1"));
        assert_eq!(MarkdownBuilder::new().build(), None);
    }

    #[test]
    fn links_become_a_list() {
        let links = [(
            "Source".to_owned(),
            Some("https://example.com/a b".to_owned()),
        )];
        let description = MarkdownBuilder::new().links(&links, "Links").build();
        assert_eq!(
            description.as_deref(),
            Some("**Links:**\n- [Source](https://example.com/a%20b)")
        );
    }

    #[test]
    fn paragraphs_keep_their_breaks() {
        let html = Html::parse_document(
            "<div id=\"pool-show\"><div><p>First <b>bold</b> line</p><p>Second</p></div></div>",
        );
        let base = Url::parse("https://rule34.xxx/index.php").unwrap();
        let text = to_markdown(&html, "#pool-show > div", &base)
            .unwrap()
            .unwrap();
        assert_eq!(text, "First **bold** line\n\nSecond");
    }
}
