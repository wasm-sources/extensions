use base64::{Engine as _, engine::general_purpose::STANDARD};
use ext_common::api::SourceError;
use url::Url;

const SALT: &str = "hhhasda";
const INITIAL_HASH: i32 = -1_640_531_527;

pub(crate) fn sign(query: &str, timestamp: &str) -> Result<String, SourceError> {
    let url = Url::parse(&format!("https://api.invalid/?{query}"))
        .map_err(|error| SourceError::Other(format!("sign url: {error}")))?;
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (key, value) in url.query_pairs() {
        let key = key.into_owned();
        let value = value.into_owned();
        if let Some(slot) = pairs.iter_mut().find(|(name, _)| *name == key) {
            slot.1 = value;
        } else {
            pairs.push((key, value));
        }
    }
    pairs.sort_by(|left, right| left.0.cmp(&right.0));
    let payload = pairs
        .iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("&");
    let encoded = STANDARD.encode(format!("{payload}{timestamp}{SALT}").as_bytes());
    Ok(hash(&encoded, timestamp))
}

fn hash(data: &str, timestamp: &str) -> String {
    let key = SALT.as_bytes();
    let mut hash = INITIAL_HASH;
    for byte in key {
        hash = (hash ^ i32::from(*byte)).rotate_left(7);
    }
    let message = format!("{data}{timestamp}{SALT}");
    for (index, (byte, &mask)) in message.bytes().zip(key.iter().cycle()).enumerate() {
        let k = i32::from(mask);
        let mix = if index % 2 == 0 { k * 8 } else { k >> 1 };
        hash = (hash ^ i32::from(byte)).rotate_left(5) ^ mix;
    }
    for byte in key {
        hash = (hash ^ (i32::from(*byte) * 16)).rotate_left(9);
    }
    format!("{:08x}", hash.cast_unsigned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_with_eight_hex_digits() {
        let signature = sign("page=1&limit=20&sort=hot_value", "1796609838").unwrap();
        assert_eq!(signature.len(), 8);
        assert!(signature.chars().all(|ch| ch.is_ascii_hexdigit()));
    }

    #[test]
    fn signature_is_stable_for_the_same_input() {
        let first = sign("a=1&b=2", "1700000000").unwrap();
        let second = sign("b=2&a=1", "1700000000").unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn empty_values_are_left_out_of_the_payload() {
        let with = sign("a=&b=2", "1700000000").unwrap();
        let without = sign("b=2", "1700000000").unwrap();
        assert_eq!(with, without);
    }
}
