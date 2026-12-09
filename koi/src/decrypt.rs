use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use aes::Aes256;
use base64::{Engine, engine::general_purpose::STANDARD};
use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
use ext_common::api::SourceError;
use regex::Regex;
use scraper::{ElementRef, Html};
use serde::Deserialize;
use sha2::{Digest, Sha512};
use url::Url;

use crate::html::{parse_selector, plain_image_url};

const PBKDF2_ITERATIONS: u32 = 999;
const JVM_REGEX_STACK_LIMIT: usize = 3000;

static ENCRYPTED_CONTENT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"var\s+htmlContent\s*=\s*("(?:[^"\\]|\\.)*")\s*;"#).ok());
static PASSPHRASE_CALL_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"CryptoJSAesDecrypt\(([^()]+),\s*htmlContent\)").ok());
static QUOTED_LITERAL_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"['"]([A-Za-z0-9]+)['"]"#).ok());
static SECRET_VAR_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"var\s+secret(One|Two|Three|DataKey)\s*=\s*['"]([^'"]+)['"]"#).ok()
});

#[derive(Deserialize)]
struct EncryptedContent {
    ciphertext: String,
    iv: String,
    salt: String,
}

struct Secrets {
    parts: Vec<String>,
    data_key: String,
}

impl Secrets {
    fn passphrase(&self) -> String {
        self.parts.concat()
    }

    fn deobfuscate(&self, url: &str) -> String {
        url.replace(&self.parts[0], ".")
            .replace(&self.parts[1], ":")
            .replace(&self.parts[2], "/")
    }
}

pub fn extract_image_urls(
    html: &str,
    document: &Html,
    base: &Url,
) -> Result<Vec<String>, SourceError> {
    let secrets = find_secrets(html);
    let encrypted = ENCRYPTED_CONTENT_RE
        .as_ref()
        .and_then(|re| re.captures(html))
        .and_then(|cap| cap.get(1))
        .map(|m| m.as_str());

    if let Some(literal) = encrypted
        && literal.len() >= JVM_REGEX_STACK_LIMIT
    {
        return Err(SourceError::Other(
            "encrypted content exceeds JVM regex stack limit".to_owned(),
        ));
    }

    if let (Some(secrets), Some(encrypted)) = (secrets, encrypted)
        && let Ok(fragment_html) = decrypt(encrypted, &secrets.passphrase())
    {
        let fragment = Html::parse_fragment(&fragment_html);
        let img_sel = parse_selector("img")?;
        let images = dedup_strings(
            fragment
                .select(&img_sel)
                .filter_map(|el| decrypted_image_url(el, &secrets, base)),
        );
        if !images.is_empty() {
            return Ok(images);
        }
    }

    let primary_sel = parse_selector("#view-chapter img")?;
    let mut elements: Vec<ElementRef<'_>> = document.select(&primary_sel).collect();
    if elements.is_empty() {
        let fallback_sel = parse_selector(
            ".chapter-content img, .reading-content img, .content-chapter img, .comic-chapter img",
        )?;
        elements = document.select(&fallback_sel).collect();
    }
    Ok(dedup_strings(
        elements
            .into_iter()
            .filter_map(|el| plain_image_url(el, base)),
    ))
}

fn find_secrets(html: &str) -> Option<Secrets> {
    if let Some(call) = PASSPHRASE_CALL_RE
        .as_ref()
        .and_then(|re| re.captures(html))
        .and_then(|cap| cap.get(1))
        .map(|m| m.as_str())
        && let Some(lit_re) = QUOTED_LITERAL_RE.as_ref()
    {
        let inlined: Vec<String> = lit_re
            .captures_iter(call)
            .filter_map(|cap| cap.get(1).map(|m| m.as_str().to_owned()))
            .collect();
        if inlined.len() >= 3 {
            let data_key = inlined[0].to_lowercase();
            return Some(Secrets {
                parts: inlined,
                data_key,
            });
        }
    }

    let var_re = SECRET_VAR_RE.as_ref()?;
    let mut vars: HashMap<&str, String> = HashMap::new();
    for cap in var_re.captures_iter(html) {
        if let (Some(k), Some(v)) = (cap.get(1), cap.get(2)) {
            vars.insert(k.as_str(), v.as_str().to_owned());
        }
    }
    let one = vars.remove("One")?;
    let two = vars.remove("Two")?;
    let three = vars.remove("Three")?;
    let data_key = vars.remove("DataKey").unwrap_or_else(|| one.to_lowercase());
    Some(Secrets {
        parts: vec![one, two, three],
        data_key,
    })
}

fn decrypt(encrypted_literal: &str, passphrase: &str) -> Result<String, SourceError> {
    let json_str: String = serde_json::from_str(encrypted_literal)
        .map_err(|err| SourceError::Other(err.to_string()))?;
    let content: EncryptedContent =
        serde_json::from_str(&json_str).map_err(|err| SourceError::Other(err.to_string()))?;

    let salt = decode_hex(&content.salt)?;
    let iv = decode_hex(&content.iv)?;
    let key = pbkdf2_hmac_sha512(passphrase.as_bytes(), &salt, PBKDF2_ITERATIONS);

    let cleaned_b64: String = content
        .ciphertext
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let mut bytes = STANDARD
        .decode(cleaned_b64)
        .map_err(|err| SourceError::Other(err.to_string()))?;
    let cipher = cbc::Decryptor::<Aes256>::new_from_slices(&key, &iv)
        .map_err(|err| SourceError::Other(err.to_string()))?;
    let decoded = cipher
        .decrypt_padded::<Pkcs7>(&mut bytes)
        .map_err(|err| SourceError::Other(err.to_string()))?;
    String::from_utf8(decoded.to_vec()).map_err(|err| SourceError::Other(err.to_string()))
}

fn decrypted_image_url(el: ElementRef<'_>, secrets: &Secrets, base: &Url) -> Option<String> {
    let attr_name = format!("data-{}", secrets.data_key);
    if let Some(obfuscated) = el.attr(&attr_name) {
        let trimmed = obfuscated.trim();
        if !trimmed.is_empty() && trimmed != "loaded" && trimmed != "stored" {
            return Some(secrets.deobfuscate(obfuscated));
        }
    }
    plain_image_url(el, base)
}

fn decode_hex(input: &str) -> Result<Vec<u8>, SourceError> {
    let bytes = input.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(SourceError::Other(format!(
            "unexpected hex string: {input}"
        )));
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for [hi_byte, lo_byte] in bytes.as_chunks::<2>().0 {
        let hi = hex_nibble(*hi_byte)?;
        let lo = hex_nibble(*lo_byte)?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8, SourceError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(SourceError::Other(format!(
            "unexpected hex digit: {}",
            char::from(byte)
        ))),
    }
}

fn hmac_sha512(key: &[u8], data: &[u8]) -> [u8; 64] {
    const BLOCK: usize = 128;
    let mut key_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        let digest = Sha512::digest(key);
        key_block[..64].copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Sha512::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha512::new();
    outer.update(opad);
    outer.update(inner_hash);
    let outer_hash = outer.finalize();
    let mut out = [0u8; 64];
    out.copy_from_slice(&outer_hash);
    out
}

fn pbkdf2_hmac_sha512(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut salt_block = Vec::with_capacity(salt.len() + 4);
    salt_block.extend_from_slice(salt);
    salt_block.extend_from_slice(&1u32.to_be_bytes());

    let mut u = hmac_sha512(password, &salt_block);
    let mut t = u;
    for _ in 1..iterations {
        u = hmac_sha512(password, &u);
        for i in 0..64 {
            t[i] ^= u[i];
        }
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&t[..32]);
    key
}

fn dedup_strings(iter: impl Iterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in iter {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use cbc::cipher::BlockModeEncrypt;

    use super::*;

    #[test]
    fn decrypts_and_deobfuscates_image_urls() {
        let passphrase = "p3Cr244zAFC2GJ6m5e";
        let salt_hex = "0102030405060708090a0b0c0d0e0f10";
        let iv_hex = "102030405060708090a0b0c0d0e0f000";
        let salt = decode_hex(salt_hex).unwrap();
        let iv = decode_hex(iv_hex).unwrap();
        let key = pbkdf2_hmac_sha512(passphrase.as_bytes(), &salt, PBKDF2_ITERATIONS);

        let plaintext = r#"<img data-p3cr24="https4zAFC2GJ6m5eGJ6m5ecdn1p3Cr24examplep3Cr24comGJ6m5e1p3Cr24jpg">"#;
        let cipher = cbc::Encryptor::<Aes256>::new_from_slices(&key, &iv).unwrap();
        let mut buf = vec![0u8; plaintext.len() + 16];
        buf[..plaintext.len()].copy_from_slice(plaintext.as_bytes());
        let encrypted = cipher
            .encrypt_padded::<Pkcs7>(&mut buf, plaintext.len())
            .unwrap();
        let b64 = STANDARD.encode(encrypted);

        let inner_json = serde_json::json!({
            "ciphertext": b64,
            "iv": iv_hex,
            "salt": salt_hex,
        })
        .to_string();
        let js_literal = serde_json::to_string(&inner_json).unwrap();
        let html = format!(
            "<script>var htmlContent = {js_literal}; CryptoJSAesDecrypt('p3Cr24'+'4zAFC2'+'GJ6m5e', htmlContent);</script>"
        );
        let doc = Html::parse_document(&html);
        let base = Url::parse("https://example.com/chap-1/").unwrap();
        let urls = extract_image_urls(&html, &doc, &base).unwrap();
        assert_eq!(urls, vec!["https://cdn1.example.com/1.jpg".to_owned()]);
    }

    #[test]
    fn falls_back_to_plain_images_when_unencrypted() {
        let html = r#"<div id="view-chapter"><img data-src="https://cdn.example.com/a.jpg"><img src="https://cdn.example.com/a.jpg"></div>"#;
        let doc = Html::parse_document(html);
        let base = Url::parse("https://example.com/chap-1/").unwrap();
        let urls = extract_image_urls(html, &doc, &base).unwrap();
        assert_eq!(urls, vec!["https://cdn.example.com/a.jpg".to_owned()]);
    }
}
