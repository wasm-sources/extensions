use super::{
    Deserialize, Fetch, Html, ImperioManhwa, Page, Response, Result, Selector, Url, Value, error,
    inertia, normalize_query, url,
};
use base64::{
    Engine,
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
};
use ext_common::api::{InterceptRule, OpenOptions};
use ext_common::webview::{TurnstileOptions, turnstile_token, with_session};
use serde_json::json;
use std::collections::HashMap;

#[derive(Deserialize)]
struct Props {
    chapter: Chapter,
    series: Series,
    pages: Vec<Image>,
    dims: Vec<Value>,
    reader: Value,
}
#[derive(Deserialize)]
struct Chapter {
    id: i32,
}
#[derive(Deserialize)]
struct Series {
    slug: String,
}
#[derive(Deserialize)]
struct Image {
    n: i32,
    src: Option<String>,
    srcset: String,
}
#[derive(Deserialize)]
struct Opened {
    ep: String,
    p: [String; 3],
    v: i32,
    k: String,
    q: String,
}
#[derive(Deserialize)]
struct Challenge {
    sitekey: String,
    action: Option<String>,
    cdata: Option<String>,
}
#[derive(Deserialize)]
struct Manifest {
    c: i32,
    d: String,
}

fn parse(response: &Response) -> Result<Option<(Props, Option<Url>)>> {
    let doc = Html::parse_document(&response.text());
    let page = inertia::<Value>(&doc)?;
    if page.component == "Reader/Locked" {
        return Ok(None);
    }
    let props: Props = serde_json::from_value(page.props).map_err(error)?;
    let entry = if props.dims.is_empty() {
        None
    } else {
        let selector =
            Selector::parse(r#"script[type=module][src*="/build/assets/"]"#).map_err(error)?;
        let src = doc
            .select(&selector)
            .next()
            .and_then(|e| e.attr("src"))
            .ok_or_else(|| error("Reader module not found"))?;
        Some(url(&response.url)?.join(src).map_err(error)?)
    };
    Ok(Some((props, entry)))
}

fn script(entry: &Url, reader: &Value, id: i32) -> String {
    let input = json!({"entry":entry.as_str(),"reader":reader,"chapterId":id});
    let function = r"(async input => {
        const entry = await import(input.entry);
        const openReader = Object.values(entry)
            .flatMap(value => value && typeof value === 'object' ? Object.values(value) : [value])
            .find(fn => {
                if (typeof fn !== 'function') return false;
                const source = Function.prototype.toString.call(fn);
                return source.includes('rk|') && source.includes('ks|');
            });
        if (!openReader) throw new Error('Reader module not found');
        const opened = openReader(input.reader, input.chapterId);
        if (!opened) throw new Error('Reader sealed');
        const {ep,p,v,k,q} = opened;
        return {ep,p,v,k,q};
    })";
    format!("{function}({input}).catch(e => ({{error:String(e)}}))")
}

fn offsite(host: &str) -> InterceptRule {
    let mismatches = host
        .char_indices()
        .map(|(i, c)| format!("{}[^{c}]", regex::escape(&host[..i])))
        .collect::<Vec<_>>()
        .join("|");
    InterceptRule::block_regex(format!(
        r"^https?://(?:{mismatches}|{}[^/:])",
        regex::escape(host)
    ))
}

impl ImperioManhwa {
    async fn open(&self, entry: &Url, props: &Props) -> Result<Opened> {
        let _guard = self.reader.lock().await;
        let base = self.base()?;
        let host = base.host_str().ok_or_else(|| error("Invalid base host"))?;
        if entry.host_str() != Some(host) || !matches!(entry.scheme(), "http" | "https") {
            return Err(error("Unexpected reader host"));
        }
        let js = script(entry, &props.reader, props.chapter.id);
        with_session(
            self.view.as_ref(),
            OpenOptions::default().block_images(true),
            |session| async move {
                session.add_intercept_rule(offsite(host)).await?;
                session.load_html(&self.site.base_url, "").await?;
                let result: Value =
                    serde_json::from_str(&session.eval_js(&js).await?).map_err(error)?;
                if let Some(message) = result
                    .pointer("/error")
                    .unwrap_or(&serde_json::Value::Null)
                    .as_str()
                {
                    return Err(error(message));
                }
                serde_json::from_value(result).map_err(error)
            },
        )
        .await
    }

    async fn manifest(
        &self,
        opened: &Opened,
        props: &Props,
        chapter: &str,
    ) -> Result<HashMap<i32, Image>> {
        let mut target = self.base()?;
        target
            .path_segments_mut()
            .map_err(|()| error("Invalid manifest path"))?
            .extend(opened.ep.split('/'))
            .push(&props.chapter.id.to_string());
        let [slug, token_key, query] = &opened.p;
        target
            .query_pairs_mut()
            .append_pair(slug, &props.series.slug)
            .append_pair(query, &opened.q);
        normalize_query(&mut target);
        let mut response = self.send(&target, Fetch::Xhr(Some(chapter))).await?;
        if response.code == 428 {
            let challenge: Challenge = serde_json::from_slice(&response.body).map_err(error)?;
            let options = TurnstileOptions {
                action: challenge.action,
                c_data: challenge.cdata,
                ..TurnstileOptions::default()
            };
            let token =
                turnstile_token(self.view.as_ref(), chapter, &challenge.sitekey, options).await?;
            target.query_pairs_mut().append_pair(token_key, &token);
            normalize_query(&mut target);
            response = self.send(&target, Fetch::Xhr(Some(chapter))).await?;
        }
        let body = serde_json::from_slice(&response.success()?.body).map_err(error)?;
        decode(opened, props.chapter.id, body)
    }

    pub(super) async fn pages(&self, chapter: &str) -> Result<Vec<Page>> {
        let response = self.document(&url(chapter)?).await?;
        let Some((mut props, entry)) = parse(&response)? else {
            return Ok(vec![]);
        };
        if let Some(entry) = entry {
            let reader = self.open(&entry, &props).await?;
            let mut images = self.manifest(&reader, &props, chapter).await?;
            for n in props.pages.len() + 1..=props.pages.len() + props.dims.len() {
                let number = i32::try_from(n).map_err(error)?;
                props.pages.push(
                    images
                        .remove(&number)
                        .ok_or_else(|| error(format!("Page {n} missing")))?,
                );
            }
        }
        let base = self.base()?;
        let host = base.host_str().ok_or_else(|| error("Invalid base host"))?;
        props
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, image)| {
                let src = image.src.as_deref().unwrap_or_else(|| {
                    image
                        .srcset
                        .rsplit(", ")
                        .next()
                        .unwrap_or_default()
                        .split(' ')
                        .next()
                        .unwrap_or_default()
                });
                let target = url(src)?;
                if !matches!(target.scheme(), "http" | "https")
                    || !target
                        .host_str()
                        .is_some_and(|h| h == host || h.ends_with(&format!(".{host}")))
                {
                    return Err(error("Unexpected image host"));
                }
                Ok(Page {
                    index: i32::try_from(index).map_err(error)?,
                    url: String::new(),
                    image_url: Some(target.into()),
                    music_key: None,
                })
            })
            .collect()
    }
}

fn decode(opened: &Opened, id: i32, body: Value) -> Result<HashMap<i32, Image>> {
    let envelope = match opened.v / 3 {
        1 if body.is_array() => json!({"c":body.get(0),"d":body.get(2)}),
        2 if body.is_object() => body
            .pointer("/r")
            .unwrap_or(&serde_json::Value::Null)
            .clone(),
        _ => body,
    };
    let manifest: Manifest = serde_json::from_value(envelope).map_err(error)?;
    if manifest.c != id {
        return Err(error("Manifest for another chapter"));
    }
    let bytes = if opened.v % 3 == 0 {
        manifest.d.into_bytes()
    } else {
        let mut bytes = URL_SAFE_NO_PAD
            .decode(&manifest.d)
            .or_else(|_| URL_SAFE.decode(&manifest.d))
            .map_err(error)?;
        if opened.v % 3 == 2 {
            if opened.k.is_empty() || !opened.k.len().is_multiple_of(2) || !opened.k.is_ascii() {
                return Err(error("Invalid reader key"));
            }
            let key = (0..opened.k.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&opened.k[i..i + 2], 16).map_err(error))
                .collect::<Result<Vec<_>>>()?;
            for (byte, k) in bytes.iter_mut().zip(key.iter().cycle()) {
                *byte ^= k;
            }
        }
        bytes
    };
    let rows: Vec<Value> = serde_json::from_slice(&bytes).map_err(error)?;
    rows.into_iter()
        .filter(|row| row["n"].as_i64().is_some_and(|n| i32::try_from(n).is_ok()))
        .map(|row| {
            let image: Image = serde_json::from_value(row).map_err(error)?;
            Ok((image.n, image))
        })
        .collect()
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests;
