use ext_common::{Response, api::SourceError};
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

use crate::{ARTIST_TAG, PAGE_SELECTOR, other};

pub(crate) struct Document {
    pub html: Html,
    base: Url,
}

impl Document {
    pub(crate) fn new(response: &Response) -> Result<Self, SourceError> {
        let html = Html::parse_document(&response.text());
        let mut base = Url::parse(&response.url).map_err(|error| other(error.to_string()))?;
        if let Some(href) = html
            .select(&selector("base[href]")?)
            .next()
            .and_then(|e| e.attr("href"))
            && !href.is_empty()
            && let Ok(resolved) = base.join(href)
        {
            base = resolved;
        }
        Ok(Self { html, base })
    }

    pub(crate) fn abs(&self, element: ElementRef<'_>, attribute: &str) -> String {
        element
            .attr(attribute)
            .map(str::trim)
            .filter(|href| !href.is_empty())
            .and_then(|href| self.base.join(href).ok())
            .map_or_else(String::new, Into::into)
    }

    pub(crate) fn has(&self, css: &str) -> Result<bool, SourceError> {
        Ok(self.html.select(&selector(css)?).next().is_some())
    }

    pub(crate) fn is_comic(&self) -> Result<bool, SourceError> {
        self.has("body.page")
    }

    pub(crate) fn first_image(&self) -> Result<Option<String>, SourceError> {
        Ok(self
            .html
            .select(&selector(PAGE_SELECTOR)?)
            .next()
            .map(|link| self.abs(link, "href")))
    }

    pub(crate) fn post_metadata(&self) -> Result<(Option<String>, Option<String>), SourceError> {
        let mut artists = Vec::new();
        let mut genres = Vec::new();
        for tag in self
            .html
            .select(&selector("footer.entry-meta a[rel=tag]")?)
            .map(text)
        {
            if let Some(artist) = tag.strip_prefix(ARTIST_TAG) {
                artists.push(artist.to_owned());
            } else {
                genres.push(tag);
            }
        }
        Ok((
            (!artists.is_empty()).then(|| artists.join(", ")),
            (!genres.is_empty()).then(|| genres.join(", ")),
        ))
    }

    pub(crate) fn description(&self) -> Result<Option<String>, SourceError> {
        let paragraphs: Vec<_> = self
            .html
            .select(&selector(".entry-content > p:not(:has(img))")?)
            .map(|p| self.markdown(p, false))
            .map(|p| normalize_markdown(&p))
            .filter(|p| !p.is_empty())
            .collect();
        Ok((!paragraphs.is_empty()).then(|| paragraphs.join("\n\n")))
    }

    fn markdown(&self, element: ElementRef<'_>, bold: bool) -> String {
        let mut output = String::new();
        for child in element.children() {
            match child.value() {
                Node::Text(raw) => {
                    let normalized = collapse_whitespace(raw);
                    let trimmed = normalized.trim_matches(' ');
                    if normalized.starts_with(' ') {
                        output.push(' ');
                    }
                    output.push_str(&escape_markdown(trimmed));
                    if normalized.len() > 1 && normalized.ends_with(' ') {
                        output.push(' ');
                    }
                }
                Node::Element(_) => {
                    if let Some(element) = ElementRef::wrap(child) {
                        self.append_element(&mut output, element, bold);
                    }
                }
                Node::Document
                | Node::Fragment
                | Node::Doctype(_)
                | Node::Comment(_)
                | Node::ProcessingInstruction(_) => {}
            }
        }
        output
    }

    fn append_element(&self, output: &mut String, element: ElementRef<'_>, bold: bool) {
        let tag = element.value().name();
        match tag {
            "br" => output.push('\n'),
            "b" | "strong" | "i" | "em" | "a" => {
                let strong = matches!(tag, "b" | "strong");
                let content = self.markdown(element, bold || strong);
                let trimmed = content.trim();
                if trimmed.is_empty() || trimmed.contains('\n') {
                    output.push_str(&content);
                    return;
                }
                let start = content.len() - content.trim_start().len();
                output.push_str(&content[..start]);
                if tag == "a" {
                    let url = self.abs(element, "href");
                    if url.starts_with("http") {
                        use std::fmt::Write as _;
                        if output.ends_with('!') {
                            output.insert(output.len() - 1, '\\');
                        }
                        let url = url
                            .replace(' ', "%20")
                            .replace('(', "%28")
                            .replace(')', "%29")
                            .replace('`', "%60");
                        let _formatted = write!(output, "[{trimmed}]({url})");
                    } else {
                        output.push_str(trimmed);
                    }
                } else {
                    let marker = if !strong {
                        "*"
                    } else if bold {
                        ""
                    } else {
                        "**"
                    };
                    let next = element
                        .next_sibling()
                        .and_then(|n| n.value().as_text())
                        .and_then(|t| t.chars().next());
                    let opens = !(output
                        .chars()
                        .next_back()
                        .is_some_and(char::is_alphanumeric)
                        && trimmed.chars().next().is_some_and(punctuation));
                    let closes = !(next.is_some_and(char::is_alphanumeric)
                        && trimmed.chars().next_back().is_some_and(punctuation));
                    let marker = if opens && closes { marker } else { "" };
                    output.push_str(marker);
                    output.push_str(trimmed);
                    output.push_str(marker);
                }
                output.push_str(&content[content.trim_end().len()..]);
            }
            "div" | "p" | "blockquote" | "section" => {
                output.push_str("\n\n");
                output.push_str(&self.markdown(element, bold));
                output.push_str("\n\n");
            }
            _ => output.push_str(&self.markdown(element, bold)),
        }
    }
}

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| other(format!("Invalid selector {css}: {error}")))
}

pub(crate) fn first<'a>(html: &'a Html, css: &str) -> Result<ElementRef<'a>, SourceError> {
    html.select(&selector(css)?)
        .next()
        .ok_or_else(|| other(format!("Missing {css}")))
}

pub(crate) fn text(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    for child in element.children() {
        match child.value() {
            Node::Text(raw) => out.push_str(raw),
            Node::Element(_) => {
                if let Some(child) = ElementRef::wrap(child) {
                    if matches!(child.value().name(), "br" | "div" | "p") {
                        out.push(' ');
                    }
                    out.extend(child.text());
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    collapse_whitespace(&out).trim_matches(' ').to_owned()
}

pub(crate) fn decode_entities(value: &str) -> String {
    if !value.contains('&') {
        return value.to_owned();
    }
    let html = Html::parse_fragment(&format!(
        "<textarea>_{} </textarea>",
        value.replace('<', "&lt;")
    ));
    let decoded: String = html.root_element().text().collect();
    decoded
        .get(1..decoded.len().saturating_sub(1))
        .unwrap_or(value)
        .to_owned()
}

fn collapse_whitespace(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            ' ' | '\t' | '\r' | '\n' | '\u{c}' | '\u{a0}' => {
                if !output.ends_with(' ') {
                    output.push(' ');
                }
            }
            '\u{200b}' | '\u{ad}' => {}
            _ => output.push(ch),
        }
    }
    output
}

fn punctuation(ch: char) -> bool {
    !ch.is_alphanumeric() && !ch.is_whitespace()
}

fn escape_markdown(text: &str) -> String {
    let mut output = String::new();
    for (i, ch) in text.char_indices() {
        let tail = &text[i + ch.len_utf8()..];
        let boundary = tail.is_empty() || tail.starts_with(char::is_whitespace);
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<')
            || (i == 0
                && (ch == '>'
                    || (matches!(ch, '#' | '-' | '+') && boundary)
                    || text.starts_with("~~~")))
            || (matches!(ch, '.' | ')')
                && boundary
                && (1..=9).contains(&i)
                && text[..i].bytes().all(|b| b.is_ascii_digit()))
        {
            output.push('\\');
        }
        output.push(ch);
    }
    output
}

fn normalize_markdown(raw: &str) -> String {
    let mut output = String::new();
    let mut blank = false;
    for line in raw.lines() {
        let line = collapse_whitespace(line);
        let line = line.trim();
        if line.is_empty() {
            blank = true;
            continue;
        }
        if !output.is_empty() {
            output.push('\n');
            if blank {
                output.push('\n');
            }
        }
        blank = false;
        output.push_str(line);
    }
    let mut backticks = output.bytes().filter(|b| *b == b'`').count();
    let mut escaped = String::new();
    for ch in output.chars() {
        if ch == '`' {
            backticks -= 1;
            if backticks > 0 {
                escaped.push('\\');
            }
        }
        escaped.push(ch);
    }
    escaped
}
