use scraper::{Html, Node};

const ABBREVIATIONS: [&str; 9] = ["Mrs", "Mr", "Ms", "Dr", "Prof", "Sr", "Jr", "Vol", "Ch"];
const PERIOD_CONTEXT: usize = 12;
const COLON_CONTEXT: usize = 12;
const MAX_WORD: usize = 10;

fn is_java_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r')
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

pub fn clean(desc: &str) -> String {
    let fragment = Html::parse_fragment(desc);
    let collapsed = collapse_spaces(&whole_text(&fragment));
    break_after_colons(&break_after_periods(&collapsed))
        .trim()
        .to_owned()
}

fn whole_text(fragment: &Html) -> String {
    let mut text = String::new();
    for node in fragment.root_element().descendants() {
        match node.value() {
            Node::Text(chunk) => text.push_str(chunk),
            Node::Element(element) if element.name() == "br" => text.push('\n'),
            _ => {}
        }
    }
    text
}

fn collapse_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for c in text.chars() {
        if is_java_space(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

fn ends_with_word(chars: &[char], word: &str) -> bool {
    let word: Vec<char> = word.chars().collect();
    let Some(start) = chars.len().checked_sub(word.len()) else {
        return false;
    };
    chars[start..] == word[..] && (start == 0 || !is_word(chars[start - 1]))
}

fn ends_with_short_word(chars: &[char]) -> bool {
    let run = chars
        .iter()
        .rev()
        .take_while(|c| c.is_ascii_alphabetic())
        .count();
    (1..=MAX_WORD).contains(&run) && (run == chars.len() || !is_word(chars[chars.len() - run - 1]))
}

fn period_breaks(chars: &[char], at: usize) -> bool {
    if at < PERIOD_CONTEXT || chars[at - PERIOD_CONTEXT..at].contains(&'.') {
        return false;
    }
    !ABBREVIATIONS
        .iter()
        .any(|word| ends_with_word(&chars[..at], word))
}

fn colon_breaks(chars: &[char], at: usize) -> bool {
    if at < COLON_CONTEXT || chars[at - COLON_CONTEXT..at].contains(&':') {
        return false;
    }
    !ends_with_short_word(&chars[..at])
}

fn break_after(
    text: &str,
    mark: char,
    breaks: fn(&[char], usize) -> bool,
    replacement: &str,
) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while let Some(&current) = chars.get(index) {
        let spaces_end = (index + 1..chars.len())
            .find(|&next| !is_java_space(chars[next]))
            .unwrap_or(chars.len());
        if current == mark && spaces_end > index + 1 && breaks(&chars, index) {
            out.push_str(replacement);
            index = spaces_end;
        } else {
            out.push(current);
            index += 1;
        }
    }
    out
}

fn break_after_periods(text: &str) -> String {
    break_after(text, '.', period_breaks, ".\n\n")
}

fn break_after_colons(text: &str) -> String {
    break_after(text, ':', colon_breaks, ":\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_break_after_a_long_enough_period() {
        assert_eq!(
            break_after_periods("A long opening sentence. Then more"),
            "A long opening sentence.\n\nThen more"
        );
    }

    #[test]
    fn abbreviations_and_short_prefixes_do_not_break() {
        assert_eq!(
            break_after_periods("A long opening Mr. Smith"),
            "A long opening Mr. Smith"
        );
        assert_eq!(
            break_after_colons("I Work with My Body summary: No synopsis"),
            "I Work with My Body summary: No synopsis"
        );
    }

    #[test]
    fn long_labels_break_after_a_colon() {
        assert_eq!(
            break_after_colons("A long opening characteristics: Then more"),
            "A long opening characteristics:\n\nThen more"
        );
    }

    #[test]
    fn whitespace_is_collapsed_and_entities_are_decoded() {
        assert_eq!(clean("  Tom&amp;Jerry\n\tshow  "), "Tom&Jerry show");
    }

    #[test]
    fn line_breaks_collapse_into_spaces() {
        assert_eq!(clean("one<br>two"), "one two");
    }
}
