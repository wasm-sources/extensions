use crate::error;
use ext_common::api::{OpenOptions, Page, SourceError, WaitUntil, WebView};
use ext_common::webview::with_session;
use serde::Deserialize;
use url::Url;

pub(crate) const POLL: &str = "window.__comikeyPayload || null";
pub(crate) fn script(base: &str) -> String {
    r##"(() => {
    if (location.origin !== "ORIGIN" || window !== window.top) return;
    const finish = result => { window.__comikeyPayload ??= result; };
    const fail = error => finish({error});
    let redirect;
    function remember(request, response) {
        const url = new URL(request, location.href);
        if (/^relay-\w+\.(epub\.rocks|comikey\.com)$/.test(url.hostname) &&
            url.pathname.endsWith("/manifest") && response) redirect = response;
    }

    const fetch = window.fetch;
    window.fetch = async function(input, ...args) {
        const response = await fetch.call(this, input, ...args);
        remember(input.url || input, response.url);
        return response;
    };
    const open = XMLHttpRequest.prototype.open;
    XMLHttpRequest.prototype.open = function(method, url, ...args) {
        this.addEventListener("load", () => remember(url, this.responseURL), {once:true});
        return open.call(this, method, url, ...args);
    };
    document.addEventListener("DOMContentLoaded", () => {
        if (document.querySelector("#unlock-full")) fail("Locked chapter, unlock in WebView.");
    });
    const read = request => new Promise((resolve,reject) => {
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error);
    });
    document.addEventListener("you-right-now:reeeeeee", async e => {
        try {
            const db = await read(indexedDB.open("firebase-app-check-database"));
            const store = "firebase-app-check-store";
            const entries = await read(db.transaction(store).objectStore(store).getAll());
            db.close();
            const value = entries[0]?.value;
            if (!value) return fail("Open chapter in WebView, then try again (token not found).");
            if (value.expireTimeMillis < Date.now()) return fail("Open chapter in WebView, then try again (token expired).");
            const manifest = JSON.parse(await e.detail);
            const manifestUrl = redirect || JSON.parse(document.querySelector("#lmao-init").textContent).manifest;
            finish({manifestUrl, act:value.token, manifest});
        } catch (err) { fail("Unknown error: " + err); }
    }, {once:true});
})()"##.replace("ORIGIN",base)
}

pub(crate) fn requested_with(mut seed: u64) -> String {
    (0..16)
        .map(|_| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            char::from(b'a' + (seed.to_be_bytes()[0] % 26))
        })
        .collect()
}

pub(crate) async fn pages(
    view: &dyn WebView,
    base: &str,
    path: &str,
    now: i64,
) -> Result<Vec<Page>, SourceError> {
    let options = OpenOptions::default().block_images(true).timeout_ms(30_000);
    let timeout = options.timeout_ms;
    let result = with_session(view, options, |session| async move {
        session.add_init_script(&script(base)).await?;
        let headers = [(
            "X-Requested-With".into(),
            requested_with(now.unsigned_abs()),
        )];
        session
            .goto(
                &format!("{base}{path}"),
                &headers,
                WaitUntil::DomContentLoaded,
            )
            .await?;
        session.wait_for_js(POLL, timeout).await
    })
    .await
    .map_err(|e| {
        let message = e.to_string().to_ascii_lowercase();
        if message.contains("timeout") || message.contains("timed out") {
            error("Timed out decrypting image links")
        } else {
            e
        }
    })?;
    parse(&result)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Payload {
    error: Option<String>,
    manifest_url: Option<String>,
    act: Option<String>,
    manifest: Option<Manifest>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    metadata: Metadata,
    reading_order: Vec<Image>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    reading_progression: String,
}

#[derive(Deserialize)]
struct Image {
    href: String,
    #[serde(rename = "type")]
    mime: String,
    height: i32,
    width: i32,
    #[serde(default)]
    alternate: Vec<Self>,
}

pub(crate) fn parse(raw: &str) -> Result<Vec<Page>, SourceError> {
    let payload: Payload = serde_json::from_str(raw).map_err(|e| error(e.to_string()))?;
    if let Some(message) = payload.error {
        return Err(error(message));
    }
    let base = Url::parse(
        payload
            .manifest_url
            .as_deref()
            .ok_or_else(|| error("Missing manifest URL"))?,
    )
    .map_err(|e| error(e.to_string()))?;
    let manifest = payload.manifest.ok_or_else(|| error("Missing manifest"))?;
    let vertical = manifest.metadata.reading_progression == "ttb";
    manifest
        .reading_order
        .iter()
        .enumerate()
        .map(|(i, image)| {
            let best = std::iter::once(image)
                .chain(&image.alternate)
                .rev()
                .filter(|v| v.mime == "image/webp")
                .max_by_key(|v| if vertical { v.width } else { v.height })
                .ok_or_else(|| error("Missing WebP image"))?;
            let mut url = base.join(&best.href).map_err(|e| error(e.to_string()))?;
            let has_act = url.query_pairs().any(|(key, _)| key == "act");
            if url.query().is_none() {
                url.set_query(base.query());
            }
            if !has_act {
                if let Some(act) = &payload.act {
                    url.query_pairs_mut().append_pair("act", act);
                } else {
                    url.query_pairs_mut().append_key_only("act");
                }
            }
            Ok(Page {
                index: i32::try_from(i).map_err(|e| error(e.to_string()))?,
                url: String::new(),
                image_url: Some(url.into()),
                music_key: None,
            })
        })
        .collect()
}
