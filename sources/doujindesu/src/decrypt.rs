use ext_common::api::SourceError;

const SALT: &str = "doujindesu-scrapers-cannot-read-this-super-secret-salt-2026-v2";
const HOUR_MS: i64 = 3_600_000;
const ENVELOPE_FIELD: &str = "_enc_resp_";

fn hour_key(hour: i32) -> String {
    let seed = format!("{SALT}_{hour}");
    let mut hash: i32 = 0;
    for byte in seed.bytes() {
        hash = hash
            .wrapping_shl(5)
            .wrapping_sub(hash)
            .wrapping_add(i32::from(byte));
    }
    let mut state = if hash == 0 {
        123_456_789
    } else {
        i64::from(hash.wrapping_abs())
    };
    let mut key = String::with_capacity(32);
    for _ in 0..32 {
        state = (state * 1_664_525 + 1_013_904_223) % 4_294_967_296;
        let code = u16::try_from(33 + state % 93).unwrap_or(63);
        key.push(char::from_u32(u32::from(code)).unwrap_or('?'));
    }
    key
}

fn candidate_keys(now_ms: i64) -> [String; 3] {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "System.currentTimeMillis()/3600000 is truncated to Int the same way"
    )]
    let hour = (now_ms / HOUR_MS) as i32;
    [hour_key(hour), hour_key(hour - 1), hour_key(hour + 1)]
}

fn xor_decode(hex: &str, key: &str) -> Vec<u8> {
    let bytes: Vec<u8> = hex
        .as_bytes()
        .chunks(2)
        .filter_map(|chunk| std::str::from_utf8(chunk).ok())
        .filter_map(|chunk| u8::from_str_radix(chunk, 16).ok())
        .collect();
    let key: Vec<u8> = key.bytes().collect();
    let mut out = Vec::with_capacity(bytes.len());
    let mut previous: u8 = 42;
    for (index, &byte) in bytes.iter().enumerate() {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "the index stays below the page size"
        )]
        let position = (index as u8).wrapping_mul(13);
        let key_byte = key.get(index % key.len()).copied().unwrap_or(0);
        out.push(byte ^ key_byte ^ position ^ previous);
        previous = previous.wrapping_add(byte);
    }
    out
}

fn url_decode(bytes: &[u8]) -> Option<String> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        match byte {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' => {
                let hex = bytes.get(index + 1..index + 3)?;
                let text = std::str::from_utf8(hex).ok()?;
                out.push(u8::from_str_radix(text, 16).ok()?);
                index += 3;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

pub(crate) fn decrypt(encrypted: &str, now_ms: i64) -> Option<String> {
    candidate_keys(now_ms)
        .iter()
        .find_map(|key| url_decode(&xor_decode(encrypted, key)))
}

pub(crate) fn unwrap_envelope(body: &str, now_ms: i64) -> Result<String, SourceError> {
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str(body) else {
        return Ok(body.to_owned());
    };
    let Some(encrypted) = map.get(ENVELOPE_FIELD).and_then(|value| value.as_str()) else {
        return Ok(body.to_owned());
    };
    decrypt(encrypted, now_ms).ok_or_else(|| SourceError::Other("Decryption failed".to_owned()))
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;

    #[test]
    fn keys_rotate_every_hour_and_are_32_printable_chars() {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "test fixture fits in i32"
        )]
        let hour = (1_796_588_435_240_i64 / HOUR_MS) as i32;
        let keys = candidate_keys(1_796_588_435_240);
        assert_eq!(keys[0], hour_key(hour));
        assert_eq!(keys[1], hour_key(hour - 1));
        assert_ne!(keys[0], keys[1]);
        assert!(keys.iter().all(|key| key.chars().count() == 32));
        assert!(
            keys.iter()
                .all(|key| key.chars().all(|c| ('!'..='~').contains(&c)))
        );
    }

    #[test]
    fn xor_decode_undoes_the_signing_scheme() {
        let key = hour_key(499_000);
        let plain = b"hello world";
        let mut encoded = String::new();
        let mut previous: u8 = 42;
        for (index, &byte) in plain.iter().enumerate() {
            let position = u8::try_from(index).unwrap_or(0).wrapping_mul(13);
            let cipher =
                byte ^ *key.as_bytes().get(index % key.len()).unwrap() ^ position ^ previous;
            previous = previous.wrapping_add(cipher);
            let _formatted = write!(encoded, "{cipher:02x}");
        }
        assert_eq!(xor_decode(&encoded, &key), plain);
    }

    #[test]
    fn url_decode_handles_plus_and_escapes() {
        assert_eq!(url_decode(b"a+b%20c").as_deref(), Some("a b c"));
        assert_eq!(url_decode(b"broken%2"), None);
    }

    #[test]
    fn plain_bodies_pass_through() {
        let body = "[{\"id\":\"x\"}]";
        assert_eq!(unwrap_envelope(body, 0).unwrap_or_default(), body);
        assert_eq!(
            unwrap_envelope("{\"_enc_resp_\":\"zz\"}", 0).unwrap_or_default(),
            ""
        );
    }
}
