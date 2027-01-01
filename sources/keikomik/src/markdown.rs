fn is_space(ch: char) -> bool {
    ch == ' ' || ch == '\t'
}

pub(crate) fn escape_markdown(text: &str) -> String {
    let without_indent = text
        .split('\n')
        .map(|line| line.trim_start_matches(is_space))
        .collect::<Vec<_>>()
        .join("\n");
    let escaped_inline: String = without_indent
        .chars()
        .flat_map(|ch| {
            if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
                vec!['\\', ch]
            } else {
                vec![ch]
            }
        })
        .collect();
    let escaped_blocks = escaped_inline
        .split('\n')
        .map(escape_line_start)
        .collect::<Vec<_>>()
        .join("\n");
    escape_paired_backticks(&escaped_blocks)
}

fn escape_line_start(line: &str) -> String {
    let Some(first) = line.chars().next() else {
        return line.to_owned();
    };
    let rest = &line[first.len_utf8()..];
    let escape = match first {
        '>' => true,
        '#' => {
            let count = line.chars().take_while(|ch| *ch == '#').count();
            count <= 6 && rest[count - 1..].chars().next().is_none_or(is_space)
        }
        '-' | '+' if rest.chars().next().is_none_or(is_space) => true,
        '~' if rest.starts_with("~~") => true,
        '-' | '=' | ':' | '|' | '~' => line
            .chars()
            .all(|ch| matches!(ch, '-' | '=' | ':' | '|' | '~' | ' ' | '\t')),
        _ => false,
    };
    if escape {
        return format!("\\{line}");
    }
    escape_ordered_marker(line).unwrap_or_else(|| line.to_owned())
}

fn escape_ordered_marker(line: &str) -> Option<String> {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return None;
    }
    let rest = &line[digits..];
    let marker = rest.chars().next()?;
    if matches!(marker, '.' | ')')
        && rest[marker.len_utf8()..]
            .chars()
            .next()
            .is_none_or(is_space)
    {
        return Some(format!(
            "{}\\{}{}",
            &line[..digits],
            &line[digits..digits + marker.len_utf8()],
            &line[digits + marker.len_utf8()..]
        ));
    }
    None
}

fn escape_paired_backticks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut remaining = text;
    while let Some(index) = remaining.find('`') {
        out.push_str(&remaining[..index]);
        let after = &remaining[index + 1..];
        if after.contains('`') {
            out.push_str("\\`");
        } else {
            out.push('`');
        }
        remaining = after;
    }
    out.push_str(remaining);
    out
}

fn rating_stars(rating: f64) -> String {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "ratings are finite and bounded to 0..=10 halves"
    )]
    let halves = ((rating - 0.5).ceil() as i64).clamp(0, 10) as usize;
    let full = halves / 2;
    let half = halves % 2;
    let empty = 5 - halves.div_ceil(2);
    format!(
        "{}{}{}",
        "★".repeat(full),
        "✬".repeat(half),
        "☆".repeat(empty)
    )
}

fn rating_number(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    format!("{rounded}")
}

#[must_use]
pub(crate) fn rating_section(rate: Option<f64>) -> Option<String> {
    let value = rate.filter(|value| value.is_finite())?;
    Some(format!("{} {}", rating_stars(value), rating_number(value)))
}

#[must_use]
pub(crate) fn alt_titles_section(titles: &[&str]) -> Option<String> {
    let mut seen: Vec<&str> = Vec::new();
    for title in titles {
        let title = title.trim();
        if !title.is_empty() && !seen.contains(&title) {
            seen.push(title);
        }
    }
    if seen.is_empty() {
        return None;
    }
    let items = seen
        .iter()
        .map(|title| format!("- {}", escape_markdown(title)))
        .collect::<Vec<_>>()
        .join("\n");
    Some(format!("**Alternative Names:**\n{items}"))
}

#[must_use]
pub(crate) enum Section {
    Rating(Option<String>),
    Inline(Option<String>),
    Block(Option<String>),
}

#[must_use]
pub(crate) fn build(sections: Vec<Section>) -> Option<String> {
    let mut out: Vec<String> = Vec::new();
    let mut last_inline = false;
    let mut last_rating = false;
    for section in sections {
        match section {
            Section::Rating(Some(text)) => {
                if !text.trim().is_empty() {
                    out.push(text);
                    last_inline = false;
                    last_rating = true;
                }
            }
            Section::Inline(Some(text)) => {
                if !text.trim().is_empty() {
                    if last_rating {
                        if let Some(last) = out.last_mut() {
                            last.push('\n');
                            last.push_str(&text);
                        }
                    } else if last_inline {
                        if let Some(last) = out.last_mut() {
                            last.push_str(" · ");
                            last.push_str(&text);
                        }
                    } else {
                        out.push(text);
                    }
                    last_inline = true;
                    last_rating = false;
                }
            }
            Section::Block(Some(text)) if !text.trim().is_empty() => {
                out.push(text);
                last_inline = false;
                last_rating = false;
            }
            Section::Rating(_) | Section::Inline(_) | Section::Block(_) => {}
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out.join("\n\n"))
    }
}

#[must_use]
pub(crate) fn info_line(facts: &[Option<&str>]) -> Option<String> {
    let parts = facts
        .iter()
        .flatten()
        .map(|fact| fact.trim())
        .filter(|fact| !fact.is_empty())
        .map(escape_markdown)
        .collect::<Vec<_>>();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratings_use_half_stars() {
        assert_eq!(rating_stars(8.81), "★★★★✬");
        assert_eq!(rating_section(Some(8.81)).as_deref(), Some("★★★★✬ 8.81"));
        assert_eq!(rating_section(Some(10.0)).as_deref(), Some("★★★★★ 10"));
        assert_eq!(rating_section(Some(0.0)).as_deref(), Some("☆☆☆☆☆ 0"));
    }

    #[test]
    fn infos_join_with_a_dot() {
        assert_eq!(
            info_line(&[Some("Manhua"), Some(" 2019 ")]).as_deref(),
            Some("Manhua · 2019")
        );
        assert_eq!(info_line(&[Some(" "), None]), None);
    }

    #[test]
    fn markdown_markers_are_escaped() {
        assert_eq!(escape_markdown("a *b* [c]"), "a \\*b\\* \\[c\\]");
        assert_eq!(escape_markdown("# title"), "\\# title");
        assert_eq!(escape_markdown("1. item"), "1\\. item");
    }

    #[test]
    fn sections_are_separated_by_blank_lines() {
        let built = build(vec![
            Section::Rating(rating_section(Some(8.81))),
            Section::Inline(info_line(&[Some("Manhua"), Some("2019")])),
            Section::Block(Some("Text".to_owned())),
        ]);
        assert_eq!(built.as_deref(), Some("★★★★✬ 8.81\nManhua · 2019\n\nText"));
    }
}
