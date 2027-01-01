use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

static MARKDOWN_INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static MARKDOWN_INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());
static MARKDOWN_BLOCK_START: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:>|#{1,6}(?:[ \t\r\n]|$)|[-+](?:[ \t\r\n]|$)|~{3}|[-=:|~][-=:|~ \t]*$)")
        .ok()
});
static MARKDOWN_ORDERED_LIST: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?m)^(\d{1,9})([.)])([ \t\r\n]|$)").ok());

pub(crate) fn escape_markdown(input: &str) -> String {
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
    let s = MARKDOWN_ORDERED_LIST.as_ref().map_or_else(
        || s.clone(),
        |re| re.replace_all(&s, r"$1\$2$3").into_owned(),
    );
    escape_backticks(&s)
}

fn escape_backticks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    for (idx, ch) in input.char_indices() {
        if ch == '`'
            && bytes
                .get(idx + 1..)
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

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=10 before cast"
)]
fn rating_stars(rating: f64, max: f64) -> String {
    let halves = (rating * 10.0 / max - 0.5).ceil().clamp(0.0, 10.0) as usize;
    let full = halves / 2;
    let half = halves % 2;
    let empty = 5usize.saturating_sub(halves.div_ceil(2));
    format!(
        "{}{}{}",
        "★".repeat(full),
        "✬".repeat(half),
        "☆".repeat(empty)
    )
}

fn format_rating_number(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    let formatted = format!("{rounded:.2}");
    formatted
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let lines: Vec<&String> = items.iter().filter(|s| !s.trim().is_empty()).collect();
    if lines.is_empty() {
        return None;
    }
    let mut out = format!("**{}:**", escape_markdown(label));
    for line in lines {
        out.push_str("\n- ");
        out.push_str(line);
    }
    Some(out)
}

#[derive(Default)]
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
    last_is_inline: bool,
    last_is_rating: bool,
}

impl MarkdownDescription {
    fn add(&mut self, section: Option<String>) {
        let Some(section) = section else {
            return;
        };
        if section.trim().is_empty() {
            return;
        }
        self.sections.push(section);
        self.last_is_inline = false;
        self.last_is_rating = false;
    }

    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = text else {
            return;
        };
        if text.trim().is_empty() {
            return;
        }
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
    }

    pub(crate) fn rating(&mut self, value: Option<f64>, votes: Option<i64>) {
        let Some(value) = value.filter(|v| v.is_finite()) else {
            return;
        };
        let suffix = votes.map_or_else(String::new, |count| format!(" ({count})"));
        let text = format!(
            "{} {}{}",
            rating_stars(value, 10.0),
            format_rating_number(value),
            suffix
        );
        self.add(Some(text));
        self.last_is_rating = true;
    }

    pub(crate) fn info(&mut self, facts: &[Option<&str>]) {
        let joined: Vec<String> = facts
            .iter()
            .filter_map(|fact| fact.map(str::trim).filter(|s| !s.is_empty()))
            .map(escape_markdown)
            .collect();
        if !joined.is_empty() {
            self.add_inline(Some(joined.join(" · ")));
        }
    }

    pub(crate) fn description(&mut self, text: Option<&str>) {
        self.add(text.map(|s| escape_markdown(s.trim())));
    }

    pub(crate) fn field(&mut self, label: &str, value: Option<&str>) {
        let formatted = value
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|v| format!("**{}:** {}", escape_markdown(label), escape_markdown(v)));
        self.add_inline(formatted);
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String], label: &str) {
        let mut seen = HashSet::new();
        let items: Vec<String> = titles
            .iter()
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .filter(|t| seen.insert((*t).to_owned()))
            .map(escape_markdown)
            .collect();
        self.add(markdown_list(label, &items));
    }

    pub(crate) fn links(&mut self, links: &[(String, String)], label: &str) {
        let items: Vec<String> = links
            .iter()
            .filter_map(|(text, url)| {
                if url.trim().is_empty() {
                    return None;
                }
                Some(format!(
                    "[{}]({})",
                    escape_markdown(text),
                    encode_markdown_url(url)
                ))
            })
            .collect();
        self.add(markdown_list(label, &items));
    }

    pub(crate) fn build(self) -> Option<String> {
        if self.sections.is_empty() {
            None
        } else {
            Some(self.sections.join("\n\n"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rating_and_info_share_block() {
        let mut md = MarkdownDescription::default();
        md.rating(Some(9.15), Some(357));
        md.info(&[Some("2020"), Some("Япония")]);
        md.description(Some("Synopsis"));
        assert_eq!(
            md.build().as_deref(),
            Some("★★★★✬ 9.15 (357)\n2020 · Япония\n\nSynopsis")
        );
    }

    #[test]
    fn escape_markdown_handles_inline_and_backticks() {
        assert_eq!(escape_markdown("a *b* `c` `d"), r"a \*b\* \`c\` `d");
        assert_eq!(escape_markdown("a `b c"), "a `b c");
    }
}
