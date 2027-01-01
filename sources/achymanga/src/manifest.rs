use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use ext_common::api::SourceError;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct Manifest {
    d: String,
}

pub(crate) fn decode_urls(manifest: &Manifest, key: &[u8]) -> Result<Vec<String>, SourceError> {
    if key.is_empty() {
        return Err(SourceError::Other("manifest key is empty".to_owned()));
    }
    let normalized: String = manifest
        .d
        .chars()
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            other => other,
        })
        .filter(|c| !c.is_whitespace() && *c != '=')
        .collect();
    let mut bytes = STANDARD_NO_PAD
        .decode(normalized)
        .map_err(|error| SourceError::Other(format!("manifest base64: {error}")))?;
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte ^= *key
            .get(index % key.len())
            .ok_or_else(|| SourceError::Other("invalid key index".to_owned()))?;
    }
    let text = String::from_utf8_lossy(&bytes);
    serde_json::from_str(&text)
        .map_err(|error| SourceError::Other(format!("manifest json: {error}")))
}

pub(crate) fn parse_manifest(raw: &str) -> Result<Manifest, SourceError> {
    serde_json::from_str(raw).map_err(|error| SourceError::Other(format!("manifest: {error}")))
}

#[cfg(test)]
mod tests {
    use base64::engine::general_purpose::STANDARD;

    use super::*;

    fn encode(urls: &[&str], key: &[u8]) -> Manifest {
        let json = serde_json::to_string(urls).unwrap_or_default();
        let mut bytes = json.into_bytes();
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte ^= *key.get(index % key.len()).unwrap();
        }
        Manifest {
            d: STANDARD.encode(bytes).replace('+', "-").replace('/', "_"),
        }
    }

    #[test]
    fn xor_key_repeats_and_urlsafe_base64_round_trips() {
        let urls = [
            "https://cdn.example/a/001.webp?s=1",
            "https://cdn.example/a/002.webp",
        ];
        let key = b"sample-key-123";
        let manifest = encode(&urls, key);
        assert_eq!(
            decode_urls(&manifest, key).ok(),
            Some(urls.map(str::to_owned).to_vec())
        );
    }

    #[test]
    fn empty_key_is_rejected() {
        let manifest = Manifest { d: String::new() };
        assert!(decode_urls(&manifest, b"").is_err());
    }
}
