use std::collections::HashSet;

use crate::html::escape_markdown;

fn rating_stars(rating: f64, max: f64) -> String {
    let halves = (rating * 10.0 / max - 0.5).ceil().clamp(0.0, 10.0);
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0..=10 before cast"
    )]
    let halves = halves as usize;
    format!(
        "{}{}{}",
        "★".repeat(halves / 2),
        "✬".repeat(halves % 2),
        "☆".repeat(5 - halves.div_ceil(2))
    )
}

fn format_rating(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    let formatted = format!("{rounded:.2}");
    formatted
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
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

    pub(crate) fn rating(&mut self, value: Option<f64>, max: f64, votes: Option<i64>) {
        let Some(value) = value.filter(|value| value.is_finite()) else {
            return;
        };
        let mut text = format!("{} {}", rating_stars(value, max), format_rating(value));
        if let Some(votes) = votes {
            use std::fmt::Write as _;
            let _formatted = write!(text, " ({votes})");
        }
        self.add(Some(text));
        self.last_is_rating = true;
    }

    pub(crate) fn info(&mut self, facts: &[Option<&str>]) {
        let joined = facts
            .iter()
            .flatten()
            .map(|fact| fact.trim())
            .filter(|fact| !fact.is_empty())
            .map(escape_markdown)
            .collect::<Vec<_>>()
            .join(" · ");
        self.add_inline(Some(joined));
    }

    pub(crate) fn description(&mut self, text: Option<&str>) {
        self.add(text.map(|text| escape_markdown(text.trim())));
    }

    pub(crate) fn field(&mut self, label: &str, values: &[String]) {
        let value = values
            .iter()
            .filter(|value| !value.trim().is_empty())
            .map(|value| value.trim())
            .collect::<Vec<_>>()
            .join(", ");
        let formatted = if value.is_empty() {
            None
        } else {
            Some(format!(
                "**{}:** {}",
                escape_markdown(label),
                escape_markdown(&value)
            ))
        };
        self.add_inline(formatted);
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

    pub(crate) fn build(self) -> Option<String> {
        if self.sections.is_empty() {
            None
        } else {
            Some(self.sections.join("\n\n"))
        }
    }
}

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    if items.is_empty() {
        return None;
    }
    let lines = items
        .iter()
        .map(|item| format!("- {item}"))
        .collect::<Vec<_>>()
        .join("\n");
    Some(format!("**{}:**\n{lines}", escape_markdown(label)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratings_show_half_stars_and_trimmed_numbers() {
        let mut md = MarkdownDescription::default();
        md.rating(Some(5.0), 5.0, Some(31));
        assert_eq!(md.build().as_deref(), Some("★★★★★ 5 (31)"));

        let mut md = MarkdownDescription::default();
        md.rating(Some(4.25), 5.0, None);
        assert_eq!(md.build().as_deref(), Some("★★★★☆ 4.25"));
    }

    #[test]
    fn info_joins_facts_and_follows_the_rating_line() {
        let mut md = MarkdownDescription::default();
        md.rating(Some(5.0), 5.0, Some(31));
        md.info(&[Some("Manhwa"), None, Some("  ")]);
        assert_eq!(md.build().as_deref(), Some("★★★★★ 5 (31)\nManhwa"));
    }

    #[test]
    fn fields_share_one_line_when_inline() {
        let mut md = MarkdownDescription::default();
        md.field("Scan", &["A".to_owned(), "B".to_owned()]);
        md.field("Type", &["Manhwa".to_owned()]);
        assert_eq!(
            md.build().as_deref(),
            Some("**Scan:** A, B · **Type:** Manhwa")
        );
    }
}
