use std::fmt::Write;
use std::path::PathBuf;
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
pub fn tape_name(request: &Request) -> String {
    let mut digest = Sha256::new();
    digest.update(format!("{} {}\n", request.method, request.url).as_bytes());
    if let Some(body) = &request.body {
        digest.update(body);
    }
    let hex = digest
        .finalize()
        .iter()
        .take(8)
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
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

fn tape(dir: &std::path::Path, request: &Request) -> Result<Response, SourceError> {
    let name = tape_name(request);
    let missing = || SourceError::Io {
        host_unreachable: false,
    };
    let meta = std::fs::read_to_string(dir.join(format!("{name}.json"))).map_err(|_| {
        SourceError::Other(format!(
            "tape: no recording for {} {}",
            request.method, request.url
        ))
    })?;
    let meta: TapeMeta = serde_json::from_str(&meta).map_err(|_| missing())?;
    let body = std::fs::read(dir.join(format!("{name}.body"))).map_err(|_| missing())?;
    Ok(Response {
        code: meta.code,
        url: meta.url,
        headers: meta.headers,
        body,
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
