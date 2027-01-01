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

#[derive(Default)]
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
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
    }

    pub(crate) fn description(&mut self, text: Option<&str>) -> &mut Self {
        self.add(text.map(|text| escape_markdown(text.trim())));
        self
    }

    pub(crate) fn build(&self) -> Option<String> {
        (!self.sections.is_empty()).then(|| self.sections.join("\n\n"))
    }
}
