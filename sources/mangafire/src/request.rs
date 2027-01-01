use std::fmt::Write as _;
use std::sync::LazyLock;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ext_common::api::SourceError;

use crate::BASE_URL;

const TABLE_1: &str = "yINlmUNho8VYJT+ibTIP+9ESiULpVEtMOoD6U6lRE0R/xwXo/Xp9NrUgC4cw/Lmo33vUyjUE40kUoEWIr/fxfNNcq2s79ShQ5NhNrFnJ4hXPwOu/SuXzIbuTQKGFvfm08E9jvCfqAtoDqvQq3dVWPQFmJjgvkISBeXY3BgANR+yVnjGbcxZ47d6kLNfZPIayTq3/YGySb1KuVZodWp/WGNAO5pfMcpaK53Hhs0allBszaMaxuouOwdxbwgxIw6YunSsXjI05Yi0j9j4eHKfSXR8Ifo/Od+8iamRfCXTyvm7NGRGYdcQ0ywcK/u6RXhrbcCm4t2eCtrDgQVecJGkQ+A==";
const KEY_1: &str = "0Ec58JOY3uBzJK9m3zqIOpdlF7UFiax9DmA=";

const TABLE_2: &str = "IUFltCxD3Oc2cwCgkJffthaOg9cgPUb0LgW6H/VtfcF0kc5F25t+aWj6JH9VOhOaY0rAFdUxlDnl5BLNvwEJvQtP5qcw7vdb/K+chnbwnspSHT8mz5lqwz41TezG0hkO06FTjJZhsyNuFLDpD2ZZxQj/QIRcF90zpmQ7Byu483WsQqUE0C342HL+JXngRB6fRzxRyVTaKu83h7UYTJ0QMt6ixFh6S3F8gqkKwrGTL3jHNBsD45UnifK8+RGtishQV2K3rujLKEkiZxpr2dYcudFW4oFsDKhad3CLBvuyTqsCo4B7mL5IKQ1vXo/MOOvq1I1d8ar9X6Ttu5KF4fZgiA==";
const KEY_2: &str = "AAdjb1iPY8CiDmq9H34tKTBF8a3oDQ==";

const TABLE_3: &str = "NQHlu1/wVO5EmkwQymF810qqY2xG1k2obcas4Z9mCsPEIFl9pRIjFxbJ7ybMHbBckT5Ton85E0FOeHezbh/mjlEYpmpnlXOS8dgrqeq2KfxImTh1YK9y0PeMNhzA1OQzSY9brYOJq/l2QnE/hwOeZIhPixVSKIUlDb5vLcH6RWKxkIEMuP0bDwIqQ71AJJaEaMJL7A6YtyIwoRT+L5v4aZzodN/0+3nOGsfblFjgxSfPzVDjNFeNl5P26+kEC/8AHgdrpAbt3hHz3HrRN1Y6e+JHgF7ncFWnoF0y3THL1S71WgWGCa6KtSzTCCG58n68nTyj2T3Sshk7utqCtMi/ZQ==";
const KEY_3: &str = "DELOJgPsVaCcblDtTGMdHzM=";

type Stage = ([u8; 256], Vec<u8>, u8);

static STAGES: LazyLock<Option<[Stage; 3]>> = LazyLock::new(|| {
    Some([
        decode_stage(TABLE_1, KEY_1, 0x5a)?,
        decode_stage(TABLE_2, KEY_2, 0x35)?,
        decode_stage(TABLE_3, KEY_3, 0xba)?,
    ])
});

fn decode_stage(table: &str, key: &str, iv: u8) -> Option<Stage> {
    Some((
        STANDARD.decode(table).ok()?.try_into().ok()?,
        STANDARD.decode(key).ok()?,
        iv,
    ))
}

fn sign(input: &str) -> Result<String, SourceError> {
    let mut data = input.as_bytes().to_vec();
    let stages = STAGES
        .as_ref()
        .ok_or_else(|| SourceError::Other("Invalid VRF configuration".to_owned()))?;
    for (table, key, iv) in stages {
        let mut previous = *iv;
        for (byte, key_byte) in data.iter_mut().zip(key.iter().cycle()) {
            previous = *table
                .get(usize::from(*byte ^ key_byte ^ previous))
                .ok_or_else(|| SourceError::Other("invalid table index".to_owned()))?;
            *byte = previous;
        }
    }
    Ok(URL_SAFE_NO_PAD.encode(data))
}

pub(crate) fn signed_url(
    path: &str,
    mut pairs: Vec<(&str, String)>,
) -> Result<String, SourceError> {
    pairs.sort_by(|left, right| left.0.encode_utf16().cmp(right.0.encode_utf16()));
    let vrf = sign(&signature_input(path, &pairs))?;
    pairs.push(("vrf", vrf));
    Ok(api_url(path, &pairs))
}

fn signature_input(path: &str, pairs: &[(&str, String)]) -> String {
    let mut input = path.to_owned();
    let mut previous = "";
    let mut index = 0;
    for (position, (key, value)) in pairs.iter().enumerate() {
        input.push(if position == 0 { '?' } else { '&' });
        if key.ends_with("[]") {
            if previous != *key {
                index = 0;
            }
            previous = key;
            input.push_str(&key.replace("[]", &format!("[{index}]")));
            index += 1;
        } else {
            input.push_str(key);
        }
        input.push('=');
        input.push_str(value);
    }
    input
}

pub(crate) fn api_url(path: &str, pairs: &[(&str, String)]) -> String {
    let mut url = format!("{BASE_URL}/api{path}");
    for (position, (key, value)) in pairs.iter().enumerate() {
        url.push(if position == 0 { '?' } else { '&' });
        encode_component(&mut url, key);
        url.push('=');
        encode_component(&mut url, value);
    }
    url
}

fn encode_component(out: &mut String, input: &str) {
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._*".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_query_with_okhttp_escaping_and_order() {
        let pairs = [
            ("tags[]", "x y+é~*".to_owned()),
            ("tags[]", "/%".to_owned()),
        ];
        assert!(
            api_url("/titles", &pairs)
                .ends_with("/api/titles?tags%5B%5D=x%20y%2B%C3%A9%7E*&tags%5B%5D=%2F%25")
        );
        assert_eq!(
            signature_input("/titles", &pairs),
            "/titles?tags[0]=x y+é~*&tags[1]=/%"
        );
    }

    #[test]
    fn signs_arbitrary_path_without_padding() {
        assert_eq!(
            sign("/tags?keyword=Example").unwrap(),
            "8sK2S6L50EZGQmiGKXZ7xfxI0U02"
        );
    }
}
