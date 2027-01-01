use scraper::{ElementRef, Node};

pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        escape_line(line.trim_start_matches([' ', '\t']), &mut out);
    }
    escape_backticks(&out)
}

fn escape_line(line: &str, out: &mut String) {
    let chars: Vec<char> = line.chars().collect();
    let first = chars.first().copied();
    let second = chars.get(1).copied();
    let block = match first {
        Some('>') => true,
        Some('#') => {
            let hashes = chars
                .iter()
                .take_while(|character| **character == '#')
                .count();
            hashes <= 6
                && (chars.len() == hashes || chars.get(hashes).is_some_and(|c| c.is_whitespace()))
        }
        Some('-' | '+') => second.is_none_or(char::is_whitespace),
        Some('~') => chars.get(1) == Some(&'~') && chars.get(2) == Some(&'~'),
        _ => false,
    };
    let rule = !chars.is_empty()
        && chars
            .iter()
            .all(|character| "-=:|~ \t".contains(*character));
    let digits = chars
        .iter()
        .take_while(|character| character.is_ascii_digit())
        .count();
    let list_marker = digits > 0
        && digits <= 9
        && matches!(chars.get(digits), Some('.' | ')'))
        && chars
            .get(digits + 1)
            .is_none_or(|character| character.is_whitespace());

    if block || rule {
        out.push('\\');
    }
    for (index, character) in chars.iter().enumerate() {
        if list_marker && index == digits {
            out.push('\\');
        }
        if matches!(character, '\\' | '*' | '_' | '[' | ']' | '<') {
            out.push('\\');
        }
        out.push(*character);
    }
}

fn escape_backticks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(position) = rest.find('`') {
        out.push_str(&rest[..position]);
        let tail = &rest[position + 1..];
        if tail.contains('`') {
            out.push('\\');
        }
        out.push('`');
        rest = tail;
    }
    out.push_str(rest);
    out
}

fn escape_syntax(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        escape_line(line.trim_start_matches([' ', '\t']), &mut out);
    }
    out
}

pub(crate) fn rating_stars(rating: f64, max: f64) -> String {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0..=10 half stars"
    )]
    let halves = (rating * 10.0 / max - 0.5).ceil().clamp(0.0, 10.0) as usize;
    format!(
        "{}{}{}",
        "★".repeat(halves / 2),
        "✬".repeat(halves % 2),
        "☆".repeat(5 - halves.div_ceil(2))
    )
}

fn decimal(value: f64) -> String {
    let rounded = format!("{value:.2}");
    let trimmed = rounded.trim_end_matches('0').trim_end_matches('.');
    trimmed.to_owned()
}

pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
}

impl MarkdownDescription {
    pub(crate) fn builder() -> Self {
        Self {
            sections: Vec::new(),
        }
    }

    fn add(mut self, section: Option<String>) -> Self {
        let Some(section) = section.filter(|section| !section.trim().is_empty()) else {
            return self;
        };
        self.sections.push(section);
        self
    }

    pub(crate) fn rating(self, rating: Option<f64>, max: u8, votes: Option<i64>) -> Self {
        let Some(value) = rating.filter(|value| value.is_finite()) else {
            return self;
        };
        let mut text = format!("{} {}", rating_stars(value, f64::from(max)), decimal(value));
        if let Some(votes) = votes {
            text.push_str(" (");
            text.push_str(&votes.to_string());
            text.push(')');
        }
        self.add(Some(text))
    }

    pub(crate) fn description(self, element: Option<ElementRef<'_>>) -> Self {
        self.add(element.map(to_markdown))
    }

    pub(crate) fn alt_titles<'a>(self, titles: impl IntoIterator<Item = &'a str>) -> Self {
        let mut seen: Vec<&str> = Vec::new();
        for title in titles {
            let title = title.trim();
            if !title.is_empty() && !seen.contains(&title) {
                seen.push(title);
            }
        }
        if seen.is_empty() {
            return self;
        }
        let mut list = format!("**{}:**", escape("Alternative Names"));
        for title in seen {
            list.push_str("\n- ");
            list.push_str(&escape(title));
        }
        self.add(Some(list))
    }

    #[must_use]
    pub(crate) fn build(self) -> Option<String> {
        let text = self.sections.join("\n\n");
        (!text.is_empty()).then_some(text)
    }
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "center"
            | "dd"
            | "details"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "header"
            | "hr"
            | "main"
            | "nav"
            | "p"
            | "pre"
            | "section"
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "tr"
    )
}

pub(crate) fn to_markdown(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    append_children(&mut out, element, false);
    normalize(&out)
}

fn append_children(out: &mut String, element: ElementRef<'_>, bold: bool) {
    for child in element.children() {
        match child.value() {
            Node::Text(text) => append_text(out, &text.text),
            Node::Element(node) => {
                let name = node.name();
                match name {
                    "br" => out.push('\n'),
                    "b" | "strong" => {
                        if let Some(element) = ElementRef::wrap(child) {
                            append_emphasis(out, element, if bold { "" } else { "**" }, true);
                        }
                    }
                    "i" | "em" => {
                        if let Some(element) = ElementRef::wrap(child) {
                            append_emphasis(out, element, "*", bold);
                        }
                    }
                    "a" => {
                        if let Some(element) = ElementRef::wrap(child) {
                            append_link(out, element, bold);
                        }
                    }
                    "ul" | "ol" => {
                        if let Some(element) = ElementRef::wrap(child) {
                            append_list(out, element, name == "ol", bold);
                        }
                    }
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        if let Some(element) = ElementRef::wrap(child) {
                            out.push_str("\n\n");
                            append_emphasis(out, element, if bold { "" } else { "**" }, true);
                            out.push_str("\n\n");
                        }
                    }
                    _ => {
                        if is_block(name) {
                            out.push_str("\n\n");
                            if let Some(element) = ElementRef::wrap(child) {
                                append_children(out, element, bold);
                            }
                            out.push_str("\n\n");
                        } else if let Some(element) = ElementRef::wrap(child) {
                            append_children(out, element, bold);
                        }
                    }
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

fn append_text(out: &mut String, raw: &str) {
    if raw.starts_with(' ') {
        out.push(' ');
    }
    out.push_str(&escape_syntax(raw.trim_matches(' ')));
    if raw.chars().count() > 1 && raw.ends_with(' ') {
        out.push(' ');
    }
}

fn append_emphasis(out: &mut String, element: ElementRef<'_>, marker: &str, bold: bool) {
    let mut content = String::new();
    append_children(&mut content, element, bold);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    out.push_str(&content[..content.len() - content.trim_start().len()]);
    if text.contains('\n') {
        out.push_str(text);
    } else {
        out.push_str(marker);
        out.push_str(text);
        out.push_str(marker);
    }
    out.push_str(&content[content.trim_end().len()..]);
}

fn append_link(out: &mut String, element: ElementRef<'_>, bold: bool) {
    let mut content = String::new();
    append_children(&mut content, element, bold);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    out.push_str(&content[..content.len() - content.trim_start().len()]);
    let url = element.attr("href").unwrap_or_default();
    if !url.starts_with("http") || text.contains('\n') {
        out.push_str(text);
    } else {
        out.push('[');
        out.push_str(text);
        out.push_str("](");
        out.push_str(
            &url.replace(' ', "%20")
                .replace('(', "%28")
                .replace(')', "%29")
                .replace('`', "%60"),
        );
        out.push(')');
    }
    out.push_str(&content[content.trim_end().len()..]);
}

fn append_list(out: &mut String, element: ElementRef<'_>, ordered: bool, bold: bool) {
    out.push_str("\n\n");
    for item in element.children().filter_map(ElementRef::wrap) {
        if item.value().name() != "li" {
            continue;
        }
        let mut content = String::new();
        append_children(&mut content, item, bold);
        let text = content.trim().lines().collect::<Vec<_>>().join("\n  ");
        if !text.is_empty() {
            let marker = if ordered { "1. " } else { "- " };
            out.push_str(marker);
            out.push_str(&text);
            out.push('\n');
        }
    }
    out.push('\n');
}

fn normalize(raw: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in raw.split('\n') {
        let line = line.trim_end_matches([' ', '\t']);
        let stripped = line.trim_start_matches([' ', '\t']);
        let keep_indent = stripped.starts_with("- ") || numbered_list(stripped);
        lines.push(if keep_indent {
            line.to_owned()
        } else {
            stripped.to_owned()
        });
    }
    let mut out = String::new();
    for line in lines {
        out.push_str(&line);
        out.push('\n');
    }
    collapse_inner_spaces(&out).trim().to_owned()
}

fn numbered_list(line: &str) -> bool {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && digits <= 9 && line[digits..].starts_with(". ")
}

fn collapse_inner_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        if character == ' ' || character == '\t' {
            let mut count = 1;
            while characters
                .peek()
                .is_some_and(|next| *next == ' ' || *next == '\t')
            {
                characters.next();
                count += 1;
            }
            let previous_is_text = out.chars().last().is_some_and(|previous| previous != '\n');
            if count >= 2 && previous_is_text {
                out.push(' ');
            } else {
                for _ in 0..count {
                    out.push(character);
                }
            }
        } else {
            out.push(character);
        }
    }
    let mut collapsed = String::with_capacity(out.len());
    let mut newlines = 0;
    for character in out.chars() {
        if character == '\n' {
            newlines += 1;
            if newlines <= 2 {
                collapsed.push(character);
            }
        } else {
            newlines = 0;
            collapsed.push(character);
        }
    }
    collapsed
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::Html;

    fn parse(html: &str) -> Html {
        Html::parse_fragment(html)
    }

    #[test]
    fn paragraph_text_is_escaped_and_entities_are_decoded() {
        let doc = parse("<p class='x'>Tom&#039;s *great* day</p>");
        let element = doc
            .select(&scraper::Selector::parse("p").unwrap())
            .next()
            .unwrap();
        assert_eq!(to_markdown(element), "Tom's \\*great\\* day");
    }

    #[test]
    fn breaks_and_emphasis_become_markdown() {
        let doc = parse("<p>one<br><strong>two</strong> <em>three</em></p>");
        let element = doc
            .select(&scraper::Selector::parse("p").unwrap())
            .next()
            .unwrap();
        assert_eq!(to_markdown(element), "one\n**two** *three*");
    }

    #[test]
    fn stars_use_the_source_maximum() {
        assert_eq!(rating_stars(3.6, 5.0), "★★★✬☆");
        assert_eq!(rating_stars(81.0, 100.0), "★★★★☆");
    }
}
