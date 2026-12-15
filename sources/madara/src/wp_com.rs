use ext_common::api::SourceError;
use ext_common::{Request, Response};
use url::Url;

use crate::Madara;

const WP_COM_HOST: &str = "i0.wp.com";

pub(crate) fn without_fit(mut request: Request) -> Request {
    let Ok(url) = Url::parse(&request.url) else {
        return request;
    };
    if url.host_str() != Some(WP_COM_HOST) {
        return request;
    }
    let params = raw_params(&url);
    let kept: Vec<String> = params
        .iter()
        .filter(|param| key_of(param) != "fit")
        .cloned()
        .collect();
    if kept.len() == params.len() {
        return request;
    }
    let mut url = url;
    set_raw_query(&mut url, &kept);
    request.url = url.into();
    request
}

impl Madara {
    pub(crate) async fn retry_wp_com(
        &self,
        request: &Request,
        mut response: Response,
    ) -> Result<Response, SourceError> {
        let mut request = request.clone();
        while response.code == 404 {
            let Some(next) = retry_request(&request) else {
                break;
            };
            request = next;
            response = self.net.send(without_fit(request.clone())).await?;
        }
        Ok(response)
    }
}

fn retry_request(request: &Request) -> Option<Request> {
    let url = Url::parse(&request.url).ok()?;
    if url.host_str() != Some(WP_COM_HOST) {
        return None;
    }
    let ssl = url
        .query_pairs()
        .find(|(key, _)| key == "ssl")
        .map(|(_, value)| value.into_owned());
    let next_ssl = match ssl
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        None => Some(0),
        Some(value) => match value.parse::<i64>().ok()? {
            n if n >= 5 => return None,
            0 => Some(2),
            n if n >= 2 => Some(n + 1),
            _ => None,
        },
    };
    let mut params: Vec<String> = raw_params(&url)
        .into_iter()
        .filter(|param| key_of(param) != "ssl")
        .collect();
    if let Some(value) = next_ssl {
        params.push(format!("ssl={value}"));
    }
    let mut next = url;
    set_raw_query(&mut next, &params);
    Some(Request {
        url: next.into(),
        ..request.clone()
    })
}

fn raw_params(url: &Url) -> Vec<String> {
    url.query().map_or_else(Vec::new, |query| {
        query
            .split('&')
            .filter(|param| !param.is_empty())
            .map(str::to_owned)
            .collect()
    })
}

fn key_of(param: &str) -> &str {
    param.split_once('=').map_or(param, |(key, _)| key)
}

fn set_raw_query(url: &mut Url, params: &[String]) {
    if params.is_empty() {
        url.set_query(None);
    } else {
        url.set_query(Some(&params.join("&")));
    }
}
