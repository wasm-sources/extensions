use super::{
    BASE, Dilar, Result,
    crypto::{self, EncryptedAssets},
    error,
};
use ext_common::{
    Request, Response,
    api::{Page, SChapter, SourceError},
};
use regex::Regex;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use url::Url;

#[derive(Deserialize)]
struct Assets {
    storage_key: String,
    pages: Vec<Image>,
}
#[derive(Deserialize)]
struct Image {
    url: String,
    order: i32,
}
#[derive(Deserialize)]
struct Release {
    media_token: String,
    assets_enc: Option<EncryptedAssets>,
    #[serde(flatten)]
    assets: Option<Assets>,
}
#[derive(Deserialize)]
struct Start {
    grant: String,
    shortener_url: String,
}
#[derive(Deserialize)]
struct Unlock {
    token: String,
}
#[derive(Deserialize)]
struct Failure {
    code: Option<String>,
}

fn parts(chapter: &SChapter) -> (&str, &str) {
    chapter
        .url
        .rsplit_once('#')
        .unwrap_or((&chapter.url, &chapter.url))
}
pub(crate) fn chapter_url(chapter: &SChapter) -> Result<String> {
    let (path, id) = parts(chapter);
    let mut url = Url::parse(&format!("{BASE}/reader")).map_err(error)?;
    url.path_segments_mut()
        .map_err(|()| error("Invalid reader URL"))?
        .extend(path.split('/'));
    url.query_pairs_mut().append_pair("release", id);
    Ok(url.into())
}
fn unlocked<T: DeserializeOwned>(r: &Response) -> Result<T> {
    if r.is_success() {
        return serde_json::from_slice(&r.body).map_err(error);
    }
    if r.header("Content-Type")
        .is_some_and(|s| s.starts_with("application/json"))
        && let Some(code) = serde_json::from_slice::<Failure>(&r.body)
            .map_err(error)?
            .code
    {
        return Err(if code == "RATE_LIMITED" {
            error("طلبات كثيرة، انتظر قليلًا ثم أعد المحاولة")
        } else {
            error(format!("تعذّر فتح الفصل ({code})، افتحه في WebView"))
        });
    }
    Err(SourceError::Http { code: r.code })
}

impl Dilar {
    async fn unlock(
        &self,
        url: &str,
        referer: &str,
        step: &str,
        body: serde_json::Value,
    ) -> Result<Response> {
        self.net
            .send(
                Request::post(
                    format!("{url}/unlock/{step}"),
                    body.to_string().into_bytes(),
                )
                .header("Referer", referer)
                .header("Origin", BASE)
                .header("Content-Type", "application/json"),
            )
            .await
    }
    async fn by_link(&self, url: &str, referer: &str) -> Result<Unlock> {
        let start: Start = unlocked(&self.unlock(url, referer, "start", json!({})).await?)?;
        let re = Regex::new(r"/r/\d+\?ref=([\w-]+)").map_err(error)?;
        let reference = re
            .captures(&start.shortener_url)
            .and_then(|c| c.get(1))
            .ok_or_else(|| error("Invalid shortener URL"))?;
        std::thread::sleep(self.hop);
        unlocked(
            &self
                .unlock(
                    url,
                    referer,
                    "claim",
                    json!({"grant":start.grant,"ref":reference.as_str()}),
                )
                .await?,
        )
    }
    pub async fn pages(&self, chapter: &SChapter) -> Result<Vec<Page>> {
        let url = format!("{BASE}/api/chapters/{}", parts(chapter).1);
        let referer = chapter_url(chapter)?;
        let free = self.unlock(&url, &referer, "free", json!({})).await?;
        let link = free.code == 409;
        let (header, unlock) = if link {
            ("X-Unlock-Token", self.by_link(&url, &referer).await?)
        } else {
            ("X-Unlock-Free-Chapter", unlocked(&free)?)
        };
        let request = Request::get(url)
            .header("Referer", referer)
            .header("Cache-Control", "no-cache")
            .header("X-DH-Pub", self.crypto.public_key())
            .header(header, &unlock.token);
        let response = self.net.send(request).await?.success()?;
        let envelope = serde_json::from_slice(&response.body).map_err(error)?;
        let release: Release =
            serde_json::from_slice(&self.crypto.decrypt(&envelope)?).map_err(error)?;
        let mut assets: Assets = if link {
            release
                .assets
                .ok_or_else(|| error("Missing release pages"))?
        } else {
            let encrypted = release
                .assets_enc
                .ok_or_else(|| error("Missing encrypted assets"))?;
            serde_json::from_slice(&crypto::decrypt_assets(
                &encrypted,
                &unlock.token,
                &release.media_token,
            )?)
            .map_err(error)?
        };
        assets.pages.sort_by_key(|p| p.order);
        let mut base = Url::parse(&format!("{BASE}/uploads/releases")).map_err(error)?;
        base.path_segments_mut()
            .map_err(|()| error("Invalid release URL"))?
            .extend(assets.storage_key.split('/'))
            .push("hq");
        (0..)
            .zip(assets.pages)
            .map(|(index, image)| {
                let mut url = base.clone();
                url.path_segments_mut()
                    .map_err(|()| error("Invalid image URL"))?
                    .push(&image.url);
                url.query_pairs_mut().append_pair("t", &release.media_token);
                Ok(Page {
                    index,
                    url: String::new(),
                    image_url: Some(url.into()),
                    music_key: None,
                })
            })
            .collect()
    }
}
