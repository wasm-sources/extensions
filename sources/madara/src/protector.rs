use aes::Aes256;
use base64::{Engine, engine::general_purpose::STANDARD};
use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
use ext_common::api::SourceError;
use md5::{Digest, Md5};
use scraper::ElementRef;
use serde::Deserialize;

use crate::error;

#[derive(Deserialize)]
struct ProtectorData {
    #[serde(rename = "ct")]
    ciphertext: String,
    #[serde(rename = "s")]
    salt: String,
}

fn decode_base64(input: &str) -> Result<Vec<u8>, SourceError> {
    STANDARD
        .decode(
            input
                .bytes()
                .filter(|byte| !byte.is_ascii_whitespace())
                .collect::<Vec<_>>(),
        )
        .map_err(|err| error(err.to_string()))
}

fn key_material(password: &[u8], salt: &[u8]) -> [u8; 48] {
    let mut material = [0; 48];
    let mut previous = Vec::new();
    for block in material.as_chunks_mut::<16>().0 {
        let mut digest = Md5::new();
        digest.update(&previous);
        digest.update(password);
        digest.update(salt);
        previous = digest.finalize().to_vec();
        block.copy_from_slice(&previous);
    }
    material
}

pub(crate) fn images(element: ElementRef<'_>) -> Result<Vec<String>, SourceError> {
    let script = if let Some(encoded) = element
        .attr("src")
        .and_then(|src| src.strip_prefix("data:text/javascript;base64,"))
    {
        String::from_utf8(decode_base64(encoded)?).map_err(|err| error(err.to_string()))?
    } else {
        element.inner_html()
    };
    let field = |key: &str| {
        script
            .split_once(key)
            .and_then(|(_, rest)| rest.split_once("';"))
            .map(|(value, _)| value)
            .ok_or_else(|| error("Missing chapter protector field"))
    };
    let password = field("wpmangaprotectornonce='")?;
    let encrypted = field("chapter_data='")?.replace("\\/", "/");
    let data: ProtectorData =
        serde_json::from_str(&encrypted).map_err(|err| error(err.to_string()))?;
    let salt = data
        .salt
        .as_bytes()
        .chunks(2)
        .map(|chunk| {
            let hex = std::str::from_utf8(chunk).map_err(|err| error(err.to_string()))?;
            u8::from_str_radix(hex, 16).map_err(|err| error(err.to_string()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let material = key_material(password.as_bytes(), &salt);
    let cipher = cbc::Decryptor::<Aes256>::new_from_slices(&material[..32], &material[32..])
        .map_err(|err| error(err.to_string()))?;
    let mut bytes = decode_base64(&data.ciphertext)?;
    let decoded = cipher
        .decrypt_padded::<Pkcs7>(&mut bytes)
        .map_err(|err| error(err.to_string()))?;
    let string: String = serde_json::from_slice(decoded).map_err(|err| error(err.to_string()))?;
    serde_json::from_str(&string).map_err(|err| error(err.to_string()))
}
