use std::fmt::Write;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use suwayomi_source_api::SourceError;
pub use suwayomi_source_api::{Http, Request, Response};

#[derive(Clone)]
pub enum Net {
    Host(Arc<dyn Http>),
    Tape(PathBuf),
}

impl std::fmt::Debug for Net {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Host(_) => formatter.write_str("Net::Host"),
            Self::Tape(dir) => formatter.debug_tuple("Net::Tape").field(dir).finish(),
        }
    }
}

#[derive(Deserialize)]
struct TapeMeta {
    method: String,
    request: String,
    url: String,
    code: u16,
    headers: Vec<(String, String)>,
}

impl Net {
    pub async fn send(&self, request: Request) -> Result<Response, SourceError> {
        match self {
            Self::Host(http) => http.send(request).await,
            Self::Tape(dir) => tape(dir, &request),
        }
    }
}

#[must_use]
pub(crate) fn tape_name(request: &Request) -> String {
    let mut digest = Sha256::new();
    digest.update(format!("{} {}\n", request.method, request.url).as_bytes());
    if let Some(body) = &request.body {
        match recorded_form(request, body) {
            Some(form) => digest.update(&form),
            None => digest.update(body),
        }
    }
    let hex = digest
        .finalize()
        .iter()
        .take(8)
        .fold(String::new(), |mut hex, byte| {
            let _formatted = write!(hex, "{byte:02x}");
            hex
        });
    let host = request
        .url
        .split("://")
        .nth(1)
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .unwrap_or_default();
    format!("{host}-{hex}")
}

const RECORDED_BOUNDARY: &str = "recorded-form-boundary";

fn form_boundary(request: &Request) -> Option<String> {
    let (_, value) = request
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))?;
    if !value
        .to_ascii_lowercase()
        .starts_with("multipart/form-data")
    {
        return None;
    }
    let boundary = value
        .split(';')
        .find_map(|part| part.trim().strip_prefix("boundary="))?;
    Some(boundary.trim_matches('"').to_owned())
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn recorded_part(part: &[u8], form: &mut Vec<u8>) -> Option<()> {
    let part = part.strip_prefix(b"\r\n")?;
    let split = find(part, b"\r\n\r\n")?;
    let headers = std::str::from_utf8(part.get(..split)?).ok()?;
    let content = part.get(split + 4..)?.strip_suffix(b"\r\n")?;
    form.extend_from_slice(format!("--{RECORDED_BOUNDARY}\r\n").as_bytes());
    for line in headers.split("\r\n") {
        let (name, _) = line.split_once(':')?;
        if !name.trim().eq_ignore_ascii_case("content-length") {
            form.extend_from_slice(line.as_bytes());
            form.extend_from_slice(b"\r\n");
        }
    }
    form.extend_from_slice(b"\r\n");
    form.extend_from_slice(content);
    form.extend_from_slice(b"\r\n");
    Some(())
}

fn recorded_form(request: &Request, body: &[u8]) -> Option<Vec<u8>> {
    let delimiter = format!("--{}", form_boundary(request)?).into_bytes();
    let mut rest = body.strip_prefix(delimiter.as_slice())?;
    let mut form = Vec::new();
    loop {
        if rest.starts_with(b"--") {
            form.extend_from_slice(format!("--{RECORDED_BOUNDARY}--\r\n").as_bytes());
            return Some(form);
        }
        let end = find(rest, &delimiter)?;
        recorded_part(rest.get(..end)?, &mut form)?;
        rest = rest.get(end + delimiter.len()..)?;
    }
}

fn split_url(url: &str) -> Option<(&str, &str, &str)> {
    let rest = url.split_once("://")?.1;
    let rest = rest.split('#').next().unwrap_or_default();
    let (host_path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (host, path) = host_path
        .find('/')
        .map_or((host_path, "/"), |at| host_path.split_at(at));
    Some((host, path, query))
}

fn cache_parameter(host: &str, path: &str) -> Option<&'static str> {
    let first = path
        .trim_start_matches('/')
        .split('/')
        .next()
        .unwrap_or_default();
    match host {
        "api.mangak.io" | "api.comizy.io" | "api.toontop.io" => {
            let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
            let chapters = segments.len() == 3
                && *segments.first()? == "titles"
                && !segments.get(1)?.is_empty()
                && *segments.get(2)? == "chapters";
            chapters.then_some("cv")
        }
        "hipapi1.s3file.top" => matches!(path, "/v1/mangas" | "/v1/manga/chapters").then_some("_"),
        "astral-manga.fr" => (first == "manga").then_some("_"),
        "www.xasiat.com" => (path == "/search/search" || first == "albums").then_some("_"),
        _ => None,
    }
}

fn cache_key(url: &str) -> Option<String> {
    let (host, path, query) = split_url(url)?;
    let parameter = cache_parameter(host, path)?;
    let pairs: Vec<&str> = query.split('&').filter(|pair| !pair.is_empty()).collect();
    let mut values = pairs
        .iter()
        .filter_map(|pair| pair.strip_prefix(parameter)?.strip_prefix('='));
    let value = values.next()?;
    if values.next().is_some()
        || value.len() != 13
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let kept: Vec<&str> = pairs
        .into_iter()
        .filter(|pair| pair.split('=').next() != Some(parameter))
        .collect();
    Some(format!("{host}{path}?{}", kept.join("&")))
}

fn cached_recording(dir: &Path, request: &Request) -> io::Result<Option<String>> {
    if request.method != "GET" {
        return Ok(None);
    }
    let (Some(key), Some((host, _, _))) = (cache_key(&request.url), split_url(&request.url)) else {
        return Ok(None);
    };
    let prefix = format!("{host}-");
    let mut matches = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let Some(stem) = path.file_stem().and_then(|name| name.to_str()) else {
            continue;
        };
        if path.extension().is_none_or(|ext| ext != "json") || !stem.starts_with(&prefix) {
            continue;
        }
        let meta: TapeMeta = serde_json::from_slice(&std::fs::read(&path)?)?;
        if meta.method == "GET" && cache_key(&meta.request).as_ref() == Some(&key) {
            matches.push((stem.to_owned(), meta.code));
        }
    }
    matches.sort();
    let Some((first, status)) = matches.first() else {
        return Ok(None);
    };
    if !(matches!(status, 200 | 404) || host == "hipapi1.s3file.top" && *status == 400) {
        return Ok(None);
    }
    let body = std::fs::read(dir.join(format!("{first}.body")))?;
    for (name, code) in matches.iter().skip(1) {
        if code != status || std::fs::read(dir.join(format!("{name}.body")))? != body {
            return Ok(None);
        }
    }
    Ok(Some(first.clone()))
}

pub(crate) const TAPE_ERROR: &str = "tape: ";

fn tape(dir: &Path, request: &Request) -> Result<Response, SourceError> {
    let exact = tape_name(request);
    read_tape(dir, request, &exact).map_err(|error| {
        SourceError::Other(format!(
            "{TAPE_ERROR}{}: {error}",
            dir.join(exact).display()
        ))
    })
}

fn read_tape(dir: &Path, request: &Request, exact: &str) -> io::Result<Response> {
    let fallback = if dir.join(format!("{exact}.json")).try_exists()? {
        None
    } else {
        cached_recording(dir, request)?
    };
    let name = fallback.as_deref().unwrap_or(exact);
    let meta: TapeMeta = serde_json::from_slice(&std::fs::read(dir.join(format!("{name}.json")))?)?;
    if meta.method != request.method
        || (fallback.is_none() && meta.request != request.url)
        || !(100..=599).contains(&meta.code)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid tape metadata",
        ));
    }
    Ok(Response {
        code: meta.code,
        url: meta.url,
        headers: meta.headers,
        body: std::fs::read(dir.join(format!("{name}.body")))?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Recorded {
        method: String,
        request: String,
    }

    #[test]
    fn multipart_forms_are_rewritten_like_okhttp() {
        let request = Request {
            method: "POST".to_owned(),
            url: "https://example.com/a".to_owned(),
            headers: vec![(
                "Content-Type".to_owned(),
                "multipart/form-data; boundary=xyz".to_owned(),
            )],
            body: None,
        };
        let body =
            b"--xyz\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nhello\r\n--xyz--\r\n";
        let expected = "--recorded-form-boundary\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nhello\r\n--recorded-form-boundary--\r\n";
        assert_eq!(
            recorded_form(&request, body).as_deref(),
            Some(expected.as_bytes())
        );
    }

    #[test]
    fn cache_keys_drop_only_the_cache_buster() {
        assert_eq!(
            cache_key("https://www.xasiat.com/albums/tags/teen?mode=async&from=1&_=1797306643912")
                .as_deref(),
            Some("www.xasiat.com/albums/tags/teen?mode=async&from=1")
        );
        assert_eq!(
            cache_key("https://api.mangak.io/titles/abc/chapters?cv=1797306643912&page=2")
                .as_deref(),
            Some("api.mangak.io/titles/abc/chapters?page=2")
        );
        assert_eq!(
            cache_key("https://hipapi1.s3file.top/v1/manga/chapters?mid=a&page=2&_=1797306643912")
                .as_deref(),
            Some("hipapi1.s3file.top/v1/manga/chapters?mid=a&page=2")
        );
        assert_eq!(
            cache_key("https://hipapi1.s3file.top/v1/manga?_=1797306643912"),
            None
        );
        assert_eq!(cache_key("https://www.xasiat.com/albums/x?_=123"), None);
        assert_eq!(
            cache_key("https://example.com/albums/x?_=1797306643912"),
            None
        );
        assert_eq!(
            cache_key("https://api.mangak.io/titles/abc?cv=1797306643912"),
            None
        );
    }

    #[test]
    fn tape_names_match_the_host_recordings() {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/hentaifox/en/tape");
        let mut checked = 0;
        for entry in std::fs::read_dir(&dir).unwrap().filter_map(Result::ok) {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let meta: Recorded =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            if meta.method != "GET" {
                continue;
            }
            let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
            assert_eq!(tape_name(&Request::get(meta.request)), stem);
            checked += 1;
        }
        assert!(checked > 5);
    }
}
