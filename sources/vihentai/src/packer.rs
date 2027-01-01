use std::sync::LazyLock;

use ext_common::api::SourceError;
use regex::Regex;

const BASE_CHARSET: &str = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ+/";

static PACKED_ARGS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"\}\("(.+)",\s*([0-9]+),\s*"([^"]+)",\s*([0-9]+),\s*([0-9]+),\s*([0-9]+)\)"#).ok()
});

static IMAGE_URL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""(https?:\\?/\\?/[^"]+\.\w{3,4})""#).ok());

fn error(message: &str) -> SourceError {
    SourceError::Other(message.to_owned())
}

pub(crate) fn extract_image_urls(script: &str) -> Result<Vec<String>, SourceError> {
    Ok(image_urls(&unpack(script)?))
}

fn image_urls(decoded: &str) -> Vec<String> {
    let Some(regex) = IMAGE_URL.as_ref() else {
        return Vec::new();
    };
    regex
        .captures_iter(decoded)
        .filter_map(|capture| capture.get(1))
        .map(|url| url.as_str().replace("\\/", "/"))
        .collect()
}

fn unpack(script: &str) -> Result<String, SourceError> {
    let regex = PACKED_ARGS
        .as_ref()
        .ok_or_else(|| error("bad packed args regex"))?;
    let captures = regex
        .captures(script)
        .ok_or_else(|| error("Could not parse packed script arguments"))?;
    let group = |index: usize| {
        captures
            .get(index)
            .map(|matched| matched.as_str())
            .ok_or_else(|| error("missing packed script argument"))
    };
    let data = group(1)?;
    let charset = group(3)?;
    let offset: i64 = group(4)?
        .parse()
        .map_err(|_error| error("bad packed script offset"))?;
    let base: usize = group(5)?
        .parse()
        .map_err(|_error| error("bad packed script base"))?;
    let charset_chars: Vec<char> = charset.chars().collect();
    let delimiter = *charset_chars
        .get(base)
        .ok_or_else(|| error("packed script delimiter missing"))?;
    let data_chars: Vec<char> = data.chars().collect();
    let mut decoded = String::new();
    let mut index = 0;
    while index < data_chars.len() {
        let mut segment = String::new();
        while index < data_chars.len()
            && *data_chars
                .get(index)
                .ok_or_else(|| SourceError::Other("invalid data_chars index".to_owned()))?
                != delimiter
        {
            segment.push(
                *data_chars
                    .get(index)
                    .ok_or_else(|| SourceError::Other("invalid data_chars index".to_owned()))?,
            );
            index += 1;
        }
        index += 1;
        for (position, character) in charset_chars.iter().enumerate() {
            segment = segment.replace(*character, &position.to_string());
        }
        let value = base_convert(&segment, base);
        let code = u32::try_from(value.wrapping_sub(offset).rem_euclid(65_536)).unwrap_or(0);
        if let Some(character) = char::from_u32(code) {
            decoded.push(character);
        }
    }
    Ok(decoded)
}

fn base_convert(digits: &str, from_base: usize) -> i64 {
    let characters: Vec<char> = BASE_CHARSET.chars().take(from_base).collect();
    let base = i64::try_from(from_base).unwrap_or(i64::MAX);
    let mut total: i64 = 0;
    for (power, character) in digits.chars().rev().enumerate() {
        if let Some(position) = characters
            .iter()
            .position(|candidate| *candidate == character)
        {
            let position = i64::try_from(position).unwrap_or(i64::MAX);
            let weight = base
                .checked_pow(u32::try_from(power).unwrap_or(u32::MAX))
                .unwrap_or(i64::MAX);
            total = total.wrapping_add(position.wrapping_mul(weight));
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_a_packed_script() {
        let script = r#"eval(function(h,u,n,t,e,r){return r}("1000001",0,"01|",0,2,0))"#;
        assert_eq!(unpack(script).unwrap(), "A");
        assert!(extract_image_urls("no packed data").is_err());
    }

    #[test]
    fn extracts_and_unescapes_image_urls() {
        let decoded =
            r#""https:\/\/img.example\/data\/1\/0.jpg","https:\/\/img.example\/data\/1\/1.webp""#;
        assert_eq!(
            image_urls(decoded),
            vec![
                "https://img.example/data/1/0.jpg".to_owned(),
                "https://img.example/data/1/1.webp".to_owned()
            ]
        );
    }

    #[test]
    fn converts_digits_in_any_base() {
        assert_eq!(base_convert("10", 10), 10);
        assert_eq!(base_convert("ff", 16), 255);
        assert_eq!(base_convert("", 10), 0);
        assert_eq!(base_convert("2", 10), 2);
        assert_eq!(base_convert("7", 8), 7);
    }
}
