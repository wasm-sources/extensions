use std::collections::HashSet;

use scraper::ElementRef;
use url::Url;

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => {
            base.join(value).map_or_else(|_| String::new(), Into::into)
        }
        _ => String::new(),
    }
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

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_val),
                bytes.get(index + 2).copied().and_then(hex_val),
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

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn escape_markdown(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (index, line) in input.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start_matches([' ', '\t']);
        let mut escaped = String::with_capacity(trimmed.len());
        for ch in trimmed.chars() {
            if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
                escaped.push('\\');
            }
            escaped.push(ch);
        }
        out.push_str(&escape_block_line(&escaped));
    }
    escape_backticks(&out)
}

fn escape_block_line(line: &str) -> String {
    let bytes = line.as_bytes();
    let Some(&first) = bytes.first() else {
        return String::new();
    };
    if first == b'>' {
        return format!("\\{line}");
    }
    if first == b'#' {
        let hashes = bytes.iter().take_while(|&&byte| byte == b'#').count();
        if (1..=6).contains(&hashes)
            && bytes.get(hashes).is_none_or(|_| {
                line.get(hashes..)
                    .is_some_and(|rest| rest.starts_with(char::is_whitespace))
            })
        {
            return format!("\\{line}");
        }
    }
    if matches!(first, b'-' | b'+')
        && bytes.get(1).is_none_or(|_| {
            line.get(1..)
                .is_some_and(|rest| rest.starts_with(char::is_whitespace))
        })
    {
        return format!("\\{line}");
    }
    if line.starts_with("~~~") {
        return format!("\\{line}");
    }
    if matches!(first, b'-' | b'=' | b':' | b'|' | b'~')
        && bytes
            .iter()
            .all(|&byte| matches!(byte, b'-' | b'=' | b':' | b'|' | b'~' | b' ' | b'\t'))
    {
        return format!("\\{line}");
    }
    let digits = bytes
        .iter()
        .take_while(|&&byte| byte.is_ascii_digit())
        .count();
    if (1..=9).contains(&digits)
        && matches!(bytes.get(digits), Some(b'.' | b')'))
        && bytes
            .get(digits + 1)
            .is_none_or(|_| line[digits + 1..].starts_with(char::is_whitespace))
    {
        return format!("{}\\{}", &line[..digits], &line[digits..]);
    }
    line.to_owned()
}

fn escape_backticks(text: &str) -> String {
    let Some(last) = text.rfind('`') else {
        return text.to_owned();
    };
    let mut out = String::with_capacity(text.len());
    for (index, ch) in text.char_indices() {
        if ch == '`' && index < last {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub(crate) fn markdown_description(plot: Option<&str>, alt_titles: &[String]) -> Option<String> {
    let mut sections = Vec::new();
    if let Some(plot) = plot.map(str::trim).filter(|plot| !plot.is_empty()) {
        sections.push(escape_markdown(plot));
    }
    let mut seen = HashSet::new();
    let titles: Vec<String> = alt_titles
        .iter()
        .map(|title| title.trim())
        .filter(|title| !title.is_empty())
        .filter(|title| seen.insert((*title).to_owned()))
        .map(|title| format!("- {}", escape_markdown(title)))
        .collect();
    if !titles.is_empty() {
        sections.push(format!("**Alternative Names:**\n{}", titles.join("\n")));
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_domain_decodes_the_path() {
        assert_eq!(
            strip_domain("https://mangaraw.ink/manga/kingudamu/chapter-896"),
            "/manga/kingudamu/chapter-896"
        );
        assert_eq!(
            strip_domain("https://mangaraw.ink/manga/a%20b/"),
            "/manga/a b/"
        );
    }

    #[test]
    fn markdown_syntax_is_escaped() {
        assert_eq!(escape_markdown("- list"), "\\- list");
        assert_eq!(escape_markdown("a *b* [c]"), "a \\*b\\* \\[c\\]");
        assert_eq!(escape_markdown("1. step"), "1\\. step");
    }

    #[test]
    fn description_lists_alternative_names() {
        let description = markdown_description(Some("Plot."), &["Kingdom".to_owned()]);
        assert_eq!(
            description.as_deref(),
            Some("Plot.\n\n**Alternative Names:**\n- Kingdom")
        );
        assert_eq!(markdown_description(None, &[]), None);
        assert_eq!(
            markdown_description(None, &["Kingdom".to_owned()]).as_deref(),
            Some("**Alternative Names:**\n- Kingdom")
        );
    }
}
