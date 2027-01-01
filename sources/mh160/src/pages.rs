use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ext_common::api::{Page, SourceError};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;

const PATH_SEPARATOR: &str = "$qingtiandy$";
const LEGACY_IMAGE_HOST: &str = "https://mhpic6.tgmhfc.uk";
const IMAGE_HOSTS: [&str; 5] = [
    "https://mhpic5er.tgmhfc.uk",
    "https://mhpic789-5.tgmhfc.uk",
    "https://mhpic7fr.tgmhfc.uk",
    "https://mhpicwt.tgmhfc.uk",
    "https://mhpicwx.tgmhfc.uk",
];
const FIRST_HOSTED_CHAPTER: i64 = 542_724;
const MURL_PATTERN: &str = r#"qTcms_S_m_murl_e\s*=\s*"([^"]+)""#;
const PID_PATTERN: &str = r#"qTcms_S_p_id\s*=\s*"(\d+)""#;
const FORM_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'.')
    .remove(b'-')
    .remove(b'*')
    .remove(b'_');

fn capture(html: &str, pattern: &str) -> Result<Option<String>, SourceError> {
    let regex = Regex::new(pattern).map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(regex
        .captures(html)
        .and_then(|captures| captures.get(1))
        .map(|value| value.as_str().to_owned()))
}

pub(crate) fn page_list(html: &str, base_url: &str) -> Result<Vec<Page>, SourceError> {
    let encoded = capture(html, MURL_PATTERN)?
        .ok_or_else(|| SourceError::Other("找不到图片列表，页面结构可能已更改".to_owned()))?;
    let compact: String = encoded
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
        .collect();
    let bytes = STANDARD
        .decode(compact)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let decoded = String::from_utf8_lossy(&bytes).into_owned();
    if decoded.contains("+http://") || decoded.contains("+https://") {
        return Err(SourceError::Other("该章节已下架".to_owned()));
    }
    let chapter_id = capture(html, PID_PATTERN)?
        .and_then(|digits| digits.parse::<i64>().ok())
        .unwrap_or(0);
    let host = image_host(chapter_id);
    Ok(decoded
        .split(PATH_SEPARATOR)
        .filter(|path| !path.trim().is_empty())
        .enumerate()
        .map(|(index, path)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(image_url(path, host, base_url)),
            music_key: None,
        })
        .collect())
}

fn image_host(chapter_id: i64) -> &'static str {
    if chapter_id <= FIRST_HOSTED_CHAPTER {
        return LEGACY_IMAGE_HOST;
    }
    let count = i64::try_from(IMAGE_HOSTS.len()).unwrap_or(1);
    usize::try_from(chapter_id % count)
        .ok()
        .and_then(|index| IMAGE_HOSTS.get(index).copied())
        .unwrap_or(LEGACY_IMAGE_HOST)
}

fn image_url(path: &str, host: &str, base_url: &str) -> String {
    if path.starts_with("http") {
        path.to_owned()
    } else if path.starts_with('/') {
        format!("{host}{}", encode_path(path))
    } else {
        format!("{base_url}/statics/pic/?p={}", form_encode(path))
    }
}

fn encode_path(path: &str) -> String {
    path.split('/')
        .map(|segment| form_encode(segment).replace('+', "%20"))
        .collect::<Vec<_>>()
        .join("/")
}

fn form_encode(value: &str) -> String {
    utf8_percent_encode(value, FORM_SET)
        .to_string()
        .replace("%20", "+")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_depends_on_the_chapter_id() {
        assert_eq!(image_host(542_724), LEGACY_IMAGE_HOST);
        assert_eq!(image_host(542_725), IMAGE_HOSTS[542_725 % 5]);
    }

    #[test]
    fn paths_are_encoded_like_urlencoder() {
        assert_eq!(encode_path("/a b/c+d.jpg"), "/a%20b/c%2Bd.jpg");
        assert_eq!(form_encode("a b*~"), "a+b*%7E");
    }

    #[test]
    fn relative_paths_go_through_the_statics_proxy() {
        assert_eq!(
            image_url("x y.jpg", LEGACY_IMAGE_HOST, "https://www.mh160mh.com"),
            "https://www.mh160mh.com/statics/pic/?p=x+y.jpg"
        );
    }
}
