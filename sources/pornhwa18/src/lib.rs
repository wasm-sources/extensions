#[cfg(target_arch = "wasm32")]
mod wasm;
use async_trait::async_trait;
use ext_common::api::{
    FilterChange, MangaUpdate, MangasPage, Page, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::{Value, json};
use std::sync::Arc;
use url::Url;
const BASE: &str = "https://pornhwa18.com";
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub struct Pornhwa18 {
    info: SourceInfo,
    net: Net,
}
fn error(s: &str) -> SourceError {
    SourceError::Other(s.to_owned())
}
fn resolve(reference: &Value, objects: &[Value], depth: usize) -> Result<Value, SourceError> {
    if depth > 100 {
        return Err(error("Qwik reference depth exceeded"));
    }
    let index = usize::from_str_radix(
        reference
            .as_str()
            .ok_or_else(|| error("Invalid Qwik reference"))?,
        36,
    )
    .map_err(|e| error(&e.to_string()))?;
    let value = objects
        .get(index)
        .ok_or_else(|| error("Missing Qwik object"))?;
    match value {
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| Ok((k.clone(), resolve(v, objects, depth + 1)?)))
            .collect::<Result<serde_json::Map<_, _>, SourceError>>()
            .map(Value::Object),
        Value::Array(a) => a
            .iter()
            .map(|v| resolve(v, objects, depth + 1))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        Value::String(s) if s == "\u{1}" => Ok(Value::Null),
        Value::String(s) if s.starts_with(|c: char| c < ' ') => {
            Ok(Value::String(s.chars().skip(1).collect()))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Ok(value.clone()),
    }
}
fn string(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_owned()
}
fn manga(v: &Value, details: bool) -> SManga {
    let slug = string(v, "slug");
    let mut m = SManga {
        url: v["id"].to_string(),
        title: Some(string(v, "title")),
        thumbnail_url: v["poster"]
            .as_str()
            .map(|s| s.replace("/188.165.221.196/", "/manhwa18.com/")),
        ..SManga::default()
    };
    m.memo.insert("slug".into(), json!(slug));
    if details {
        let tax = v["taxonomy_relation"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let names = |kind: &str| {
            tax.iter()
                .map(|t| &t["taxonomy"])
                .filter(|t| t["type"] == kind)
                .filter_map(|t| t["name"].as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        m.author = Some(names("author")).filter(|s| !s.is_empty());
        m.artist = Some(names("artist")).filter(|s| !s.is_empty());
        let mut genres = Vec::new();
        if let Some(t) = v["type"].as_str() {
            genres.push(t.to_owned());
        }
        let g = names("genre");
        if !g.is_empty() {
            genres.push(g);
        }
        m.genre = Some(genres.join(", "));
        m.genres = m.effective_genres();
        m.original_language = v["type"]
            .as_str()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned);
        m.alt_titles = v["alter"].as_str().map(str::to_owned).into_iter().collect();
        let mut description = string(v, "synopsis");
        let alter = string(v, "alter");
        if !alter.trim().is_empty() {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str("Alternative titles: ");
            description.push_str(&alter);
        }
        m.description = Some(description);
        m.status = match v["status"].as_str() {
            Some("on-going") => 1,
            Some("end") => 2,
            Some("on-hold") => 6,
            _ => 0,
        };
        m.initialized = true;
    }
    m
}
fn chapters(v: &Value) -> Vec<SChapter> {
    let slug = string(v, "slug");
    v["chapters"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let n = c["chapter"].as_f64().unwrap_or(-1.0);
            let number = n.to_string();
            let date = c["created_at"]
                .as_str()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map_or(0, |d| d.timestamp_millis());
            let mut chapter = SChapter {
                url: c["id"].to_string(),
                name: format!("Chapter {number}"),
                number: Some(ext_common::metadata::chapter_number_string(n)),
                chapter_number: number.parse().unwrap_or(-1.0),
                date_upload: date,
                ..SChapter::default()
            };
            chapter.memo.insert("slug".into(), json!(slug));
            chapter.memo.insert("chapter".into(), json!(number));
            chapter
        })
        .collect()
}
impl Pornhwa18 {
    #[must_use]
    pub fn new(lang: &str, net: Net, _: Clock) -> Self {
        Self {
            net,
            info: SourceInfo {
                id: 4_714_693_291_518_819_083,
                name: "Pornhwa18".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Pornhwa18 ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    async fn load(&self, url: &str) -> Result<Value, SourceError> {
        let r = self.net.send(Request::get(url)).await?.success()?;
        let root: Value = serde_json::from_str(&r.text()).map_err(|e| error(&e.to_string()))?;
        let objs = root
            .pointer("/_objs")
            .unwrap_or(&serde_json::Value::Null)
            .as_array()
            .ok_or_else(|| error("Missing Qwik objects"))?;
        let value = resolve(
            root.pointer("/_entry").unwrap_or(&serde_json::Value::Null),
            objs,
            0,
        )?;
        value
            .pointer("/loaders")
            .unwrap_or(&serde_json::Value::Null)
            .as_object()
            .and_then(|m| m.values().find(|v| !v.is_null()))
            .cloned()
            .ok_or_else(|| error("Missing Qwik loader"))
    }
    async fn list(&self, mut url: Url, page: i32) -> Result<MangasPage, SourceError> {
        url.path_segments_mut()
            .map_err(|()| error("Invalid URL"))?
            .pop_if_empty()
            .push("q-data.json");
        if page > 1 {
            url.query_pairs_mut().append_pair("page", &page.to_string());
        }
        let data = self.load(url.as_str()).await?;
        let all = data.as_array().ok_or_else(|| error("Invalid listing"))?;
        let offset = usize::try_from(page.saturating_sub(1))
            .unwrap_or_default()
            .saturating_mul(18);
        Ok(MangasPage {
            mangas: all
                .iter()
                .skip(offset)
                .filter(|v| !string(v, "slug").trim().is_empty())
                .map(|v| manga(v, false))
                .collect(),
            has_next_page: all.len() >= offset + 18,
        })
    }
}
#[async_trait]
impl Source for Pornhwa18 {
    async fn filters(&self) -> Result<Vec<ext_common::api::Filter>, SourceError> {
        Ok(Vec::new())
    }
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(
            Url::parse(&format!("{BASE}/popular")).map_err(|e| error(&e.to_string()))?,
            page,
        )
        .await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(Url::parse(BASE).map_err(|e| error(&e.to_string()))?, page)
            .await
    }
    async fn search(
        &self,
        page: i32,
        query: &str,
        _: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let parts: Vec<_> = url
                .path_segments()
                .into_iter()
                .flatten()
                .filter(|v| !v.is_empty())
                .collect();
            let mangas = if url.host_str() == Some("pornhwa18.com")
                && parts.len() >= 2
                && *parts.first().ok_or(SourceError::NotFound)? == "comic"
            {
                vec![manga(
                    &self
                        .load(&format!(
                            "{BASE}/comic/{}/q-data.json",
                            *parts.get(1).ok_or(SourceError::NotFound)?
                        ))
                        .await?,
                    true,
                )]
            } else {
                Vec::new()
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let mut url = Url::parse(BASE).map_err(|e| error(&e.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| error("Invalid URL"))?
            .pop_if_empty()
            .push("search")
            .push(query.trim());
        self.list(url, page).await
    }
    async fn manga_update(
        &self,
        m: SManga,
        _: Vec<SChapter>,
        _: bool,
        _: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = string(&Value::Object(m.memo), "slug");
        let data = self
            .load(&format!("{BASE}/comic/{slug}/q-data.json"))
            .await?;
        Ok(MangaUpdate {
            manga: manga(&data, true),
            chapters: chapters(&data),
            related: None,
        })
    }
    async fn page_list(&self, c: &SChapter) -> Result<Vec<Page>, SourceError> {
        let memo = Value::Object(c.memo.clone());
        let data = self
            .load(&format!(
                "{BASE}/comic/{}/chapter-{}/q-data.json",
                string(&memo, "slug"),
                string(&memo, "chapter")
            ))
            .await?;
        let images = data
            .pointer("/data/chapters/0/images")
            .unwrap_or(&serde_json::Value::Null)
            .as_object()
            .ok_or_else(|| error("Missing images"))?;
        let mut images: Vec<_> = images.iter().collect();
        images.sort_by_key(|(k, _)| k.parse::<i32>().unwrap_or_default());
        Ok(images
            .iter()
            .enumerate()
            .map(|(i, (_, v))| Page {
                index: i32::try_from(i).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(string(v, "src")),
                music_key: None,
            })
            .collect())
    }
    async fn urls(
        &self,
        m: Option<&SManga>,
        c: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            m.map(|m| {
                format!(
                    "{BASE}/comic/{}/",
                    string(&Value::Object(m.memo.clone()), "slug")
                )
            }),
            c.iter()
                .map(|c| {
                    let memo = Value::Object(c.memo.clone());
                    Some(format!(
                        "{BASE}/comic/{}/chapter-{}/",
                        string(&memo, "slug"),
                        string(&memo, "chapter")
                    ))
                })
                .collect(),
        ))
    }
    async fn set_preference(
        &self,
        _: usize,
        _: ext_common::api::PrefValue,
    ) -> Result<Vec<ext_common::api::Preference>, SourceError> {
        Ok(Vec::new())
    }
    async fn image_url(&self, p: &Page) -> Result<String, SourceError> {
        p.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<ext_common::api::Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
    async fn fetch_image(
        &self,
        p: &Page,
        progress: Option<tokio::sync::mpsc::Sender<i32>>,
    ) -> Result<ext_common::api::Fetched, SourceError> {
        let f = self.fetch_thumbnail(&self.image_url(p).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(f)
    }
}
#[cfg(test)]
mod tests {
    use super::resolve;
    use serde_json::json;

    #[test]
    fn resolves_qwik_values() {
        let objects = vec![
            json!({"name":"1", "empty":"2"}),
            json!("title"),
            json!("\u{0001}"),
        ];
        assert_eq!(
            resolve(&json!("0"), &objects, 0).ok(),
            Some(json!({"name":"title", "empty":null}))
        );
        assert!(resolve(&json!("z"), &objects, 0).is_err());
    }
}
