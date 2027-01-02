use std::sync::LazyLock;

use ext_common::api::SourceError;
use ext_common::{Net, Request, Response};
use regex::Regex;
use sha2::{Digest, Sha256};

use crate::dto::Challenge;

static CHALLENGE_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"_challange = (.+?);").ok());

pub(crate) fn is_challenge_page(body: &str) -> bool {
    body.contains("window.__challange") || body.contains("_challange =")
}

pub(crate) fn solve_pow(token: &str, difficulty: u32) -> u64 {
    if difficulty == 0 {
        return 0;
    }
    let shift = 32_u32.saturating_sub(difficulty);
    for nonce in 0_u64.. {
        let mut hasher = Sha256::new();
        hasher.update(token.as_bytes());
        hasher.update(b":");
        hasher.update(nonce.to_string().as_bytes());
        let digest = hasher.finalize();
        let prefix = u32::from_be_bytes(
            digest
                .get(..4)
                .and_then(|bytes| bytes.try_into().ok())
                .unwrap_or([0; 4]),
        );
        if difficulty >= 32 {
            if prefix == 0 {
                return nonce;
            }
        } else if (prefix >> shift) == 0 {
            return nonce;
        }
    }
    0
}

pub(crate) async fn solve_challenge(
    net: &Net,
    base_url: &str,
    body: &str,
) -> Result<(), SourceError> {
    let regex = CHALLENGE_REGEX
        .as_ref()
        .ok_or_else(|| SourceError::Other("invalid challenge regex".into()))?;
    let payload = regex
        .captures(body)
        .and_then(|caps| caps.get(1))
        .map(|matched| matched.as_str())
        .ok_or_else(|| SourceError::Other("Challenge payload not found".into()))?;
    let challenge: Challenge =
        serde_json::from_str(payload).map_err(|error| SourceError::Other(error.to_string()))?;
    let nonce = solve_pow(&challenge.token, challenge.difficulty);
    let request = Request::post(format!("{base_url}/"), Vec::new())
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("x-challange-token", challenge.token)
        .header("x-challange-nonce", nonce.to_string());
    let response = net.send(request).await?;
    if !response.is_success() {
        return Err(SourceError::Other(format!(
            "Challenge validation failed: {}",
            response.code
        )));
    }
    Ok(())
}

pub(crate) async fn bootstrap(net: &Net, base_url: &str) -> Result<(), SourceError> {
    let response = net.send(Request::get(format!("{base_url}/"))).await?;
    let body = response.text();
    if is_challenge_page(&body) {
        solve_challenge(net, base_url, &body).await?;
        let _reloaded = net.send(Request::get(format!("{base_url}/"))).await?;
    }
    Ok(())
}

pub(crate) async fn send_with_challenge(
    net: &Net,
    base_url: &str,
    request: Request,
) -> Result<Response, SourceError> {
    let retry_request = request.clone();
    let response = net.send(request).await?;
    let body = response.text();
    if !is_challenge_page(&body) {
        return Ok(response);
    }
    solve_challenge(net, base_url, &body).await?;
    net.send(retry_request).await
}

#[cfg(test)]
mod tests {
    use super::solve_pow;
    use sha2::{Digest, Sha256};

    #[test]
    fn pow_solver_produces_leading_zero_bits() {
        let token = "sample-token";
        let difficulty = 12;
        let nonce = solve_pow(token, difficulty);
        let digest = Sha256::digest(format!("{token}:{nonce}").as_bytes());
        let prefix = u32::from_be_bytes(
            digest
                .get(..4)
                .and_then(|bytes| bytes.try_into().ok())
                .unwrap_or([0; 4]),
        );
        assert_eq!(prefix >> (32 - difficulty), 0);
    }
}
