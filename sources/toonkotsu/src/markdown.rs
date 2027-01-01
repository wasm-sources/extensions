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
    let indented = MARKDOWN_INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |regex| regex.replace_all(input, "").into_owned(),
    );
    let inline = MARKDOWN_INLINE.as_ref().map_or_else(
        || indented.clone(),
        |regex| regex.replace_all(&indented, r"\$0").into_owned(),
    );
    let blocks = MARKDOWN_BLOCK_START.as_ref().map_or_else(
        || inline.clone(),
        |regex| regex.replace_all(&inline, r"\$0").into_owned(),
    );
    let ordered = MARKDOWN_ORDERED_LIST.as_ref().map_or_else(
        || blocks.clone(),
        |regex| regex.replace_all(&blocks, r"$1\$2$3").into_owned(),
    );
    escape_backticks(&ordered)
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

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=10 before cast"
)]
fn rating_stars(rating: f64, max: f64) -> String {
    let halves = (rating * 10.0 / max - 0.5).ceil().clamp(0.0, 10.0) as usize;
    format!(
        "{}{}{}",
        "★".repeat(halves / 2),
        "✬".repeat(halves % 2),
        "☆".repeat(5usize.saturating_sub(halves.div_ceil(2)))
    )
}

fn format_rating_number(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    format!("{rounded:.2}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let lines: Vec<&String> = items
        .iter()
        .filter(|item| !item.trim().is_empty())
        .collect();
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
        match (self.last_is_rating, self.last_is_inline) {
            (true, _) => {
                if let Some(last) = self.sections.last_mut() {
                    last.push('\n');
                    last.push_str(&text);
                }
            }
            (false, true) => {
                if let Some(last) = self.sections.last_mut() {
                    last.push_str(" · ");
                    last.push_str(&text);
                }
            }
            (false, false) => self.sections.push(text),
        }
        self.last_is_inline = true;
        self.last_is_rating = false;
    }

    pub(crate) fn rating(&mut self, value: Option<f64>) {
        let Some(value) = value.filter(|value| value.is_finite()) else {
            return;
        };
        let text = format!(
            "{} {}",
            rating_stars(value, 10.0),
            format_rating_number(value)
        );
        self.add(Some(text));
        self.last_is_rating = true;
    }

    pub(crate) fn info(&mut self, facts: &[Option<&str>]) {
        let joined = facts
            .iter()
            .flatten()
            .filter(|fact| !fact.trim().is_empty())
            .map(|fact| escape_markdown(fact.trim()))
            .collect::<Vec<_>>()
            .join(" · ");
        self.add_inline(Some(joined));
    }

    pub(crate) fn markdown(&mut self, text: Option<&str>) {
        self.add(text.map(|value| value.trim().to_owned()));
    }

    pub(crate) fn links(&mut self, links: &[(String, Option<String>)]) {
        let items: Vec<String> = links
            .iter()
            .filter_map(|(text, url)| {
                let url = url.as_deref().filter(|url| !url.trim().is_empty())?;
                Some(format!(
                    "[{}]({})",
                    escape_markdown(text),
                    encode_markdown_url(url)
                ))
            })
            .collect();
        self.add(markdown_list("Links", &items));
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String]) {
        let mut seen = HashSet::new();
        let items: Vec<String> = titles
            .iter()
            .map(|title| title.trim())
            .filter(|title| !title.is_empty())
            .filter(|title| seen.insert((*title).to_owned()))
            .map(escape_markdown)
            .collect();
        self.add(markdown_list("Alternative Names", &items));
    }

    #[must_use]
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
    fn builds_full_description_matching_upstream() {
        let mut md = MarkdownDescription::default();
        md.rating(Some(7.84));
        md.info(&[Some("2018")]);
        md.markdown(Some("  Synopsis text  "));
        md.links(&[(
            "AniList".to_owned(),
            Some("https://anilist.co/manga/106130".to_owned()),
        )]);
        md.alt_titles(&["Alt A".to_owned(), "Alt A".to_owned(), "Alt B".to_owned()]);
        assert_eq!(
            md.build().as_deref(),
            Some(
                "★★★★☆ 7.84\n2018\n\nSynopsis text\n\n**Links:**\n- [AniList](https://anilist.co/manga/106130)\n\n**Alternative Names:**\n- Alt A\n- Alt B"
            )
        );
    }
}
