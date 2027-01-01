use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ext_common::api::SourceError;

const HEADER_LEN: usize = 16;

pub(crate) fn decode_pages(payload: &str) -> Result<Vec<String>, SourceError> {
    let cleaned: String = payload
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    let raw = STANDARD
        .decode(cleaned)
        .map_err(|error| SourceError::Other(format!("invalid pages payload: {error}")))?;
    if raw.len() < HEADER_LEN {
        return Err(SourceError::Other("pages payload too short".to_owned()));
    }
    let mut plain = Vec::with_capacity(raw.len() - HEADER_LEN);
    for index in 0..raw.len() - HEADER_LEN {
        plain.push(
            *raw.get(index + HEADER_LEN)
                .ok_or_else(|| SourceError::Other("invalid raw index".to_owned()))?
                ^ *raw
                    .get(index % HEADER_LEN)
                    .ok_or_else(|| SourceError::Other("invalid raw index".to_owned()))?,
        );
    }
    let text = String::from_utf8(plain)
        .map_err(|error| SourceError::Other(format!("invalid pages text: {error}")))?;
    serde_json::from_str(&text)
        .map_err(|error| SourceError::Other(format!("invalid pages json: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_are_xored_with_their_header() {
        let key: [u8; HEADER_LEN] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let plain = r#"["https://a/1.webp","https://a/2.webp"]"#;
        let mut raw = key.to_vec();
        for (index, byte) in plain.bytes().enumerate() {
            raw.push(byte ^ *key.get(index % HEADER_LEN).unwrap());
        }
        let payload = STANDARD.encode(raw);
        let pages = decode_pages(&payload).unwrap();
        assert_eq!(pages, ["https://a/1.webp", "https://a/2.webp"]);
    }

    #[test]
    fn short_payloads_are_rejected() {
        assert!(decode_pages(&STANDARD.encode([1_u8, 2, 3])).is_err());
    }
}
