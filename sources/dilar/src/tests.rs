use super::{
    BASE, Dilar, Result,
    crypto::{ResponseCrypto, decrypt_assets},
};
use aes_gcm::{
    Aes256Gcm,
    aead::{Aead, KeyInit},
};
use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use crypto_secretbox::XSalsa20Poly1305;
use ext_common::{
    Net, Request, Response,
    api::{Http, SChapter, Source},
};
use p256::SecretKey;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

fn key(n: u8) -> ResponseCrypto {
    let mut bytes = [0; 32];
    bytes[31] = n;
    ResponseCrypto(SecretKey::from_slice(&bytes).unwrap())
}

fn envelope(data: &Value) -> Value {
    let material = B64
        .decode("1GS2OXggVxluZkhEQfe2EtJED2KVx5Vhz3PQaYFdS68cmTncKbzJ3Q7r6K28d3ZqLbCxsV-Jlfc")
        .unwrap();
    let cipher = XSalsa20Poly1305::new_from_slice(material.get(..32).unwrap()).unwrap();
    let sealed = cipher
        .encrypt(
            (material.get(32..).unwrap()).into(),
            data.to_string().as_bytes(),
        )
        .unwrap();
    json!({"v":17,"e":42,"epk":key(2).public_key(),"iv":B64.encode("fixture"),"ct":B64.encode(sealed.get(16..).unwrap()),"tag":B64.encode(sealed.get(..16).unwrap())})
}

fn encrypted(data: &Value) -> Value {
    let key = B64
        .decode("8OTt2DPuTh4EtUL3dnivfUY-ur8_wg9ST_9OxT8hC5A")
        .unwrap();
    let iv = [5; 12];
    let sealed = Aes256Gcm::new_from_slice(&key)
        .unwrap()
        .encrypt(&iv.into(), data.to_string().as_bytes())
        .unwrap();
    let (ct, tag) = sealed.split_at(sealed.len() - 16);
    json!({"e":42,"s":B64.encode("salt"),"iv":B64.encode(iv),"ct":B64.encode(ct),"tag":B64.encode(tag)})
}

#[test]
fn response_crypto() {
    let client = key(1);
    let raw = B64.decode(client.public_key()).unwrap();
    assert_eq!((raw.len(), *raw.first().unwrap()), (65, 4));
    let data = json!({"pages":[],"storage_key":"demo"});
    let media = encrypted(&data);
    let env = serde_json::from_value(envelope(&media)).unwrap();
    assert_eq!(client.decrypt(&env).unwrap(), media.to_string().as_bytes());
    assert!(key(3).decrypt(&env).is_err());
    let assets = serde_json::from_value(media).unwrap();
    assert_eq!(
        decrypt_assets(&assets, "ticket", "m+1").unwrap(),
        data.to_string().as_bytes()
    );
    assert!(decrypt_assets(&assets, "wrong", "m+1").is_err());
}

struct Mock {
    link: bool,
    steps: Mutex<Vec<String>>,
}

#[async_trait]
impl Http for Mock {
    async fn send(&self, request: Request) -> Result<Response> {
        let path = request
            .url
            .strip_prefix(&format!("{BASE}/api/chapters/7"))
            .unwrap();
        self.steps.lock().unwrap().push(path.to_owned());
        let header = |name: &str| {
            request
                .headers
                .iter()
                .find(|(k, _)| k == name)
                .map(|v| v.1.as_str())
        };
        assert_eq!(
            header("Referer"),
            Some("https://dilar.tube/reader/1/A%20B/2?release=7")
        );
        let (code, data) = if path.is_empty() {
            assert_eq!(request.method, "GET");
            assert_eq!(header("X-DH-Pub"), Some(key(1).public_key().as_str()));
            assert_eq!(
                header(if self.link {
                    "X-Unlock-Token"
                } else {
                    "X-Unlock-Free-Chapter"
                }),
                Some("ticket")
            );
            let mut assets = json!({"storage_key":"a/b","pages":[{"url":"2.jpg","order":2},{"url":"1.jpg","order":1}]});
            if !self.link {
                assets = json!({"assets_enc":encrypted(&assets)});
            }
            assets
                .as_object_mut()
                .unwrap()
                .insert("media_token".to_owned(), json!("m+1"));
            (200, envelope(&assets))
        } else {
            assert_eq!(request.method, "POST");
            let body: Value = serde_json::from_slice(request.body.as_ref().unwrap()).unwrap();
            match path {
                "/unlock/free" if self.link => (409, json!({})),
                "/unlock/free" => (200, json!({"token":"ticket"})),
                "/unlock/start" => (
                    200,
                    json!({"shortener_url":"https://example.org/r/456?ref=ab-_c&x=1","grant":"g"}),
                ),
                "/unlock/claim" => {
                    assert_eq!(body, json!({"grant":"g","ref":"ab-_c"}));
                    (200, json!({"token":"ticket"}))
                }
                _ => return Err(ext_common::api::SourceError::Unsupported),
            }
        };
        Ok(Response {
            code,
            url: request.url,
            body: data.to_string().into_bytes(),
            headers: vec![],
        })
    }
}

async fn pages(link: bool, steps: &[&str]) {
    let mock = Arc::new(Mock {
        link,
        steps: Mutex::default(),
    });
    let mut source = Dilar::new(Net::Host(Arc::<Mock>::clone(&mock)));
    source.hop = Duration::ZERO;
    source.crypto = key(1);
    let pages = source
        .page_list(&SChapter {
            url: "1/A B/2#7".into(),
            ..SChapter::default()
        })
        .await
        .unwrap();
    assert_eq!(mock.steps.lock().unwrap().as_slice(), steps);
    assert_eq!(pages.len(), 2);
    for (i, p) in (0..).zip(pages) {
        assert_eq!(p.index, i);
        assert_eq!(
            p.image_url.unwrap(),
            format!("{BASE}/uploads/releases/a/b/hq/{}.jpg?t=m%2B1", i + 1)
        );
    }
}

#[tokio::test]
async fn free_unlock() {
    pages(false, &["/unlock/free", ""]).await;
}
#[tokio::test]
async fn shortener_unlock() {
    pages(
        true,
        &["/unlock/free", "/unlock/start", "/unlock/claim", ""],
    )
    .await;
}

fn taped() -> Dilar {
    Dilar::new(Net::Tape(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/dilar/ar/tape"),
    ))
}

#[tokio::test]
async fn manga_by_url() {
    let source = taped();
    for path in ["reader/2463/title/140?release=211725", "series/2463/title"] {
        let result = source
            .search(1, &format!("{BASE}/{path}"), &[])
            .await
            .unwrap();
        assert!(result.mangas.first().unwrap().initialized);
        assert_eq!(
            result.mangas.first().unwrap().url,
            "2463/How to Get My Husband on My Side"
        );
    }
    for url in [
        "https://example.org/series/2463",
        "https://dilar.tube/series/no",
        "https://dilar.tube/blog/2463",
    ] {
        assert_eq!(source.search(1, url, &[]).await.unwrap().mangas.len(), 0);
    }
}

#[tokio::test]
async fn dynamic_filters() {
    let source = taped();
    source.filters().await.unwrap();
    let filters = source.filters().await.unwrap();
    assert!(
        matches!(filters.get(5).unwrap(),ext_common::api::Filter::Group{name,..} if name=="أسلوب")
    );
    let changes = serde_json::from_value::<Vec<_>>(json!([
    {"position":5,"groupChange":{"position":0,"triState":"INCLUDE"}},
    {"position":0,"groupChange":{"position":1,"triState":"EXCLUDE"}},
    {"position":2,"groupChange":{"position":4,"checkBoxState":true}}
    ]))
    .unwrap();
    let body: Value =
        serde_json::from_slice(&source.search_body(1, "", &changes).await.unwrap()).unwrap();
    assert_eq!(
        *body.get("categories").unwrap().get("include").unwrap(),
        json!([7])
    );
    assert_eq!(
        *body.get("seriesType").unwrap().get("exclude").unwrap(),
        json!(["1", "99"])
    );
    assert_eq!(
        *body
            .get("translationStatus")
            .unwrap()
            .get("include")
            .unwrap(),
        json!(["licensed"])
    );
}
