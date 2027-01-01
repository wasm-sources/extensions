use std::sync::LazyLock;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ext_common::api::SourceError;
use regex::Regex;
use sha2::{Digest, Sha256};

const IV_SIZE: usize = 12;
const BOX_KEY: &str = "1153b3c534368ded1f8386fe03beaa5ebb166a15f4275e25";

pub(crate) fn sha256_key(input: &str) -> Vec<u8> {
    Sha256::digest(input.as_bytes()).to_vec()
}

fn last_chars(text: &str, count: usize) -> &str {
    match text.char_indices().rev().nth(count.saturating_sub(1)) {
        Some((index, _)) => &text[index..],
        None => text,
    }
}

pub(crate) fn decrypt_box(iv: &str, data: &str, token: &str) -> Result<String, SourceError> {
    let key = sha256_key(&format!("{BOX_KEY}|{}", last_chars(token, 24)));
    let iv = STANDARD
        .decode(iv)
        .map_err(|error| SourceError::Other(format!("invalid iv: {error}")))?;
    let ciphertext = STANDARD
        .decode(data)
        .map_err(|error| SourceError::Other(format!("invalid box: {error}")))?;
    if iv.len() != IV_SIZE {
        return Err(SourceError::Other("invalid iv length".to_owned()));
    }
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|error| SourceError::Other(format!("invalid key: {error}")))?;
    let plaintext = cipher
        .decrypt(Nonce::from_slice(&iv), ciphertext.as_ref())
        .map_err(|error| SourceError::Other(format!("decrypt failed: {error}")))?;
    String::from_utf8(plaintext)
        .map_err(|error| SourceError::Other(format!("invalid utf-8: {error}")))
}

pub(crate) fn escape_markdown(input: &str) -> String {
    static INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
    static INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());
    static BLOCK: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(r"(?m)^(?:>|#{1,6}(?:[ \t\r\n]|$)|[-+](?:[ \t\r\n]|$)|~{3}|[-=:|~][-=:|~ \t]*$)")
            .ok()
    });
    static ORDERED: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(?m)^([0-9]{1,9})([.)])([ \t\r\n]|$)").ok());
    let text = INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |re| re.replace_all(input, "").into_owned(),
    );
    let text = INLINE.as_ref().map_or_else(
        || text.clone(),
        |re| re.replace_all(&text, r"\$0").into_owned(),
    );
    let text = BLOCK.as_ref().map_or_else(
        || text.clone(),
        |re| re.replace_all(&text, r"\$0").into_owned(),
    );
    let text = ORDERED.as_ref().map_or_else(
        || text.clone(),
        |re| re.replace_all(&text, r"$1\$2$3").into_owned(),
    );
    escape_backticks(&text)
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

fn rating_stars(rating: f64, max: f64) -> String {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the value is clamped to 0..=10 before the cast"
    )]
    let halves = (rating * 10.0 / max - 0.5).ceil().clamp(0.0, 10.0) as usize;
    format!(
        "{}{}{}",
        "★".repeat(halves / 2),
        "✬".repeat(halves % 2),
        "☆".repeat(5usize.saturating_sub(halves.div_ceil(2)))
    )
}

fn rating_number(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    format!("{rounded:.2}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let lines: Vec<&String> = items
        .iter()
        .filter(|line| !line.trim().is_empty())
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
        self.last_is_rating = false;
    }

    pub(crate) fn rating(&mut self, value: Option<f64>, max: f64, votes: Option<i64>) -> &mut Self {
        let Some(value) = value.filter(|value| value.is_finite()) else {
            return self;
        };
        let votes = votes.map_or_else(String::new, |votes| format!(" ({votes})"));
        self.add(Some(format!(
            "{} {}{votes}",
            rating_stars(value, max),
            rating_number(value)
        )));
        self.last_is_rating = true;
        self
    }

    pub(crate) fn description(&mut self, text: Option<&str>) -> &mut Self {
        self.add(text.map(|text| escape_markdown(text.trim())));
        self
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String], label: &str) -> &mut Self {
        let mut seen: Vec<&str> = Vec::new();
        let items: Vec<String> = titles
            .iter()
            .map(|title| title.trim())
            .filter(|title| !title.is_empty())
            .filter(|title| {
                if seen.contains(title) {
                    false
                } else {
                    seen.push(title);
                    true
                }
            })
            .map(escape_markdown)
            .collect();
        self.add(markdown_list(label, &items));
        self
    }

    pub(crate) fn build(&self) -> Option<String> {
        (!self.sections.is_empty()).then(|| self.sections.join("\n\n"))
    }
}
