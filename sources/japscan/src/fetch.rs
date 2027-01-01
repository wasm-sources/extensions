use ext_common::{Request, api::SourceError};
use url::Url;
pub(crate) enum Fetch {
    Document,
    Image,
}

impl Fetch {
    pub(crate) fn request(&self, url: &str, base: &str) -> Result<Request, SourceError> {
        let url = Url::parse(url).map_err(|e| SourceError::Other(e.to_string()))?;
        let request = Request::get(url.as_str());
        let request = match self {
            Self::Document => request
                .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7")
                .header("Upgrade-Insecure-Requests", "1")
                .header("Priority", "u=0, i"),
            Self::Image => request
                .header("Accept", "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8")
                .header("Priority", "i"),
        };
        if url.scheme() != "https" {
            return Ok(request);
        }
        let site = match url.host_str() {
            Some(host)
                if Url::parse(base)
                    .is_ok_and(|b| b.host_str() == Some(host) && b.port() == url.port()) =>
            {
                "same-origin"
            }
            Some(host) if host == "japscan.foo" || host.ends_with(".japscan.foo") => "same-site",
            _ => "cross-site",
        };
        let request = request
            .header("Referer", format!("{base}/"))
            .header("Sec-Fetch-Site", site);
        Ok(match self {
            Self::Document => request
                .header("Sec-Fetch-Dest", "document")
                .header("Sec-Fetch-Mode", "navigate")
                .header("Sec-Fetch-User", "?1"),
            Self::Image => {
                let request = request
                    .header("Sec-Fetch-Dest", "image")
                    .header("Sec-Fetch-Mode", "no-cors");
                if site == "cross-site" {
                    request.header("Sec-Fetch-Storage-Access", "active")
                } else {
                    request
                }
            }
        })
    }
}
