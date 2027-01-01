use std::collections::HashMap;
use std::sync::Arc;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use async_trait::async_trait;
use base64::Engine;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use rand::RngCore;
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.hikarinagi.org";
const IMAGE_BASE_URL: &str = "https://imagesp.yurari.moe";
const SORT_VALUES: &[&str; 5] = &[
    "latest_chapter_at",
    "heat",
    "created_at",
    "publication_date",
    "name",
];
const REGION_LABELS: &[&str] = &["全部", "日漫", "韩漫", "国漫", "其他"];
const REGION_VALUES: &[&str] = &["", "jp", "kr", "cn", "other"];
const AUDIENCE_LABELS: &[&str] = &["全部", "少年", "青年", "少女", "女性"];
const AUDIENCE_VALUES: &[&str] = &["", "shonen", "seinen", "shojo", "josei"];
const STATUS_LABELS: &[&str] = &["全部", "连载中", "已完结", "休刊"];
const STATUS_VALUES: &[&str] = &["", "serializing", "finished", "paused"];
const DECADE_LABELS: &[&str] = &["全部", "2020 年代", "2010 年代", "2000 年代", "更早"];
const DECADE_VALUES: &[&str] = &["", "2020s", "2010s", "2000s", "earlier"];
const MAGAZINE_LABELS: &[&str] = &[
    "全部",
    "週刊少年ジャンプ",
    "少年ジャンプ＋",
    "週刊少年サンデー",
    "週刊少年マガジン",
    "カドコミ",
    "アルファポリス電網浮遊都市",
    "コミックDAYS",
    "週刊少年チャンピオン",
    "モーニング",
    "ガンガンONLINE",
    "週刊ヤングマガジン",
    "週刊ヤングジャンプ",
];
const MAGAZINE_VALUES: &[&str] = &[
    "", "10659", "10752", "10678", "10702", "10855", "11315", "10860", "10724", "10673", "10786",
    "10754", "10687",
];

#[derive(Deserialize)]
struct BrowseData {
    list: BrowseList,
}

#[derive(Deserialize)]
struct BrowseList {
    items: Vec<MangaItem>,
    meta: BrowseMeta,
}

#[derive(Deserialize)]
struct BrowseMeta {
    page: i32,
    #[serde(rename = "total_pages")]
    total_pages: i32,
}

#[derive(Deserialize)]
struct MangaItem {
    id: i64,
    name: String,
    #[serde(rename = "name_cn")]
    name_cn: Option<String>,
    covers: Vec<Value>,
    #[serde(rename = "serial_status")]
    serial_status: Option<String>,
    #[serde(rename = "latest_chapter_at")]
    latest_chapter_at: Option<String>,
    summary: Option<String>,
}

impl MangaItem {
    fn to_s_manga(
        &self,
        people: Option<&HashMap<String, String>>,
        tags: Option<&[String]>,
    ) -> SManga {
        let mut memo = Map::new();
        memo.insert(
            "updateAt".to_owned(),
            Value::from(self.latest_chapter_at.as_deref().map_or(0, millis)),
        );
        SManga {
            url: self.id.to_string(),
            title: Some(self.name_cn.clone().unwrap_or_else(|| self.name.clone())),
            thumbnail_url: cover_url(&self.covers),
            author: people.and_then(|people| {
                people
                    .get("ORIGINAL_CREATOR")
                    .or_else(|| people.get("AUTHOR"))
                    .cloned()
            }),
            artist: people.and_then(|people| people.get("ART").cloned()),
            description: self.summary.clone(),
            genre: tags.map(|tags| tags.join(", ")),
            status: match self.serial_status.as_deref() {
                Some("SERIALIZING") => 1,
                Some("FINISHED") => 2,
                _ => 0,
            },
            memo,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct MangaData {
    manga: MangaItem,
    chapters: Vec<ChapterItem>,
    people: Vec<Value>,
    tags: Vec<Value>,
}

impl MangaData {
    fn people(&self) -> Option<HashMap<String, String>> {
        let people: HashMap<String, String> = self
            .people
            .iter()
            .filter_map(|entry| {
                let entry = entry.as_object()?;
                let role = entry.get("role")?.as_str()?.to_owned();
                let person = entry.get("person")?.as_object()?;
                let value = person
                    .get("trans_name")
                    .and_then(Value::as_str)
                    .or_else(|| person.get("name").and_then(Value::as_str))?
                    .to_owned();
                Some((role, value))
            })
            .collect();
        (!people.is_empty()).then_some(people)
    }

    fn tags(&self) -> Vec<String> {
        self.tags
            .iter()
            .filter_map(|entry| {
                entry
                    .as_object()?
                    .get("tag")?
                    .as_object()?
                    .get("name")?
                    .as_str()
                    .map(str::to_owned)
            })
            .collect()
    }
}

#[derive(Deserialize)]
struct ChapterItem {
    id: i64,
    title: Option<String>,
    #[serde(rename = "chapter_number")]
    number: Option<String>,
    #[serde(rename = "page_count")]
    size: Option<i32>,
}

impl ChapterItem {
    fn to_s_chapter(&self, cid: &str, timestamp: i64) -> SChapter {
        let name = self
            .title
            .as_deref()
            .filter(|title| !title.is_empty())
            .map_or_else(
                || {
                    self.number
                        .as_deref()
                        .map_or_else(String::new, |number| format!("第{number}话"))
                },
                str::to_owned,
            );
        let mut memo = Map::new();
        memo.insert("cid".to_owned(), Value::from(cid));
        SChapter {
            url: self.id.to_string(),
            name,
            scanlator: self.size.map(|size| format!("{size}P")),
            date_upload: timestamp,
            memo,
            ..SChapter::default()
        }
    }
}

pub struct Hikarinagi {
    info: SourceInfo,
    net: Net,
}

impl Hikarinagi {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = if lang == "zh" {
            3_266_193_817_034_354_049
        } else {
            0
        };
        Self {
            info: SourceInfo {
                id,
                name: "Hikarinagi".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Hikarinagi ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(format!("{BASE_URL}/mangas")),
            },
            net,
        }
    }

    async fn get(&self, url: String) -> Result<Response, SourceError> {
        self.net.send(Request::get(url)).await?.success()
    }

    async fn read<T: serde::de::DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.get(url).await?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    fn browse_url(
        page: i32,
        query: Option<&str>,
        params: &[(&str, String)],
    ) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/api/pages/mangas/browse"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("page_size", "24");
            if let Some(query) = query.filter(|query| !query.trim().is_empty()) {
                pairs.append_pair("search", query);
            }
            for (name, value) in params {
                if !value.is_empty() {
                    pairs.append_pair(name, value);
                }
            }
        }
        Ok(url.to_string())
    }

    async fn browse(&self, url: String) -> Result<MangasPage, SourceError> {
        let data: BrowseData = self.read(url).await?;
        let items = data.list.items;
        Ok(MangasPage {
            mangas: items
                .iter()
                .map(|item| item.to_s_manga(None, None))
                .collect(),
            has_next_page: data.list.meta.page < data.list.meta.total_pages,
        })
    }

    async fn data(&self, manga: &SManga) -> Result<MangaData, SourceError> {
        let url = format!("{BASE_URL}/api/pages/mangas/{}", manga.url);
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn fetch_encrypted(&self, image_url: &str) -> Result<Fetched, SourceError> {
        let Some(fragment) = Url::parse(image_url)
            .ok()
            .and_then(|url| url.fragment().map(str::to_owned))
        else {
            return self.fetch_to_file(image_url).await;
        };
        let mime = fragment
            .split('|')
            .next()
            .unwrap_or("image/jpeg")
            .to_owned();
        let mut token = [0_u8; 64];
        rand::thread_rng().fill_bytes(&mut token);
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(token);
        let body = format!("{{\"p\":\"{encoded}\"}}");
        let response = self
            .net
            .send(
                Request::post(format!("{image_url}|{encoded}"), body.into_bytes())
                    .header("Content-Type", "application/json")
                    .header("Origin", BASE_URL),
            )
            .await?
            .success()?;
        let plain = decrypt_page(&token, image_url, &response)?;
        Ok(Fetched {
            content_type: mime,
            body: plain,
        })
    }
}

fn decrypt_page(
    token: &[u8],
    image_url: &str,
    response: &Response,
) -> Result<Vec<u8>, SourceError> {
    let url = Url::parse(image_url).map_err(|error| SourceError::Other(error.to_string()))?;
    let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
    let mid = *segments.get(4).unwrap_or(&"");
    let cid = *segments.get(6).unwrap_or(&"");
    let pid = *segments.get(8).unwrap_or(&"");
    let associated = format!("manga:page:{mid}:{cid}:{pid}");
    let key: Vec<u8> = token
        .iter()
        .take(token.len() / 2)
        .zip(token.iter().skip(token.len() / 2))
        .map(|(left, right)| left ^ right)
        .collect();
    let body = &response.body;
    if body.len() < 12 {
        return Err(SourceError::Other("image response is too short".to_owned()));
    }
    let (iv, ciphertext) = body.split_at(12);
    let cipher =
        Aes256Gcm::new_from_slice(&key).map_err(|error| SourceError::Other(error.to_string()))?;
    cipher
        .decrypt(
            Nonce::from_slice(iv),
            Payload {
                msg: ciphertext,
                aad: associated.as_bytes(),
            },
        )
        .map_err(|_error| SourceError::Other("failed to decrypt the image".to_owned()))
}

fn cover_url(covers: &[Value]) -> Option<String> {
    let src = covers
        .first()?
        .as_object()?
        .get("media")?
        .as_object()?
        .get("src")?
        .as_str()?;
    Some(if src.starts_with("http") {
        src.to_owned()
    } else {
        format!("{IMAGE_BASE_URL}/{src}")
    })
}

fn millis(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

fn sort_value(filters: &[FilterChange]) -> String {
    let state = filters
        .iter()
        .rev()
        .find(|change| change.position == 0)
        .and_then(|change| change.sort_state);
    let Some(SortSelection { index, ascending }) = state else {
        return format!("{}:desc", SORT_VALUES[0]);
    };
    let Ok(index) = usize::try_from(index) else {
        return format!("{}:desc", SORT_VALUES[0]);
    };
    let field = SORT_VALUES.get(index).copied().unwrap_or(SORT_VALUES[0]);
    format!("{field}:{}", if ascending { "asc" } else { "desc" })
}

fn select_value(filters: &[FilterChange], position: i32, values: &[&str]) -> String {
    let state = filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    values.get(state).copied().unwrap_or("").to_owned()
}

#[async_trait]
impl Source for Hikarinagi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Sort {
                name: "排序".to_owned(),
                values: vec![
                    "更新时间".to_owned(),
                    "热度".to_owned(),
                    "收录时间".to_owned(),
                    "发布时间".to_owned(),
                    "标题".to_owned(),
                ],
                default: None,
            },
            Filter::Select {
                name: "地区".to_owned(),
                values: REGION_LABELS
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "受众".to_owned(),
                values: AUDIENCE_LABELS
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "状态".to_owned(),
                values: STATUS_LABELS
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "年代".to_owned(),
                values: DECADE_LABELS
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "杂志".to_owned(),
                values: MAGAZINE_LABELS
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(Self::browse_url(
            page,
            None,
            &[("sort", "heat:desc".to_owned())],
        )?)
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(Self::browse_url(
            page,
            None,
            &[("sort", "latest_chapter_at:desc".to_owned())],
        )?)
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let params = [
            ("sort", sort_value(filters)),
            ("region", select_value(filters, 1, REGION_VALUES)),
            ("audience", select_value(filters, 2, AUDIENCE_VALUES)),
            ("status", select_value(filters, 3, STATUS_VALUES)),
            ("decade", select_value(filters, 4, DECADE_VALUES)),
            ("magazine_id", select_value(filters, 5, MAGAZINE_VALUES)),
        ];
        let params: Vec<(&str, String)> = params
            .into_iter()
            .filter(|(_, value)| !value.is_empty())
            .collect();
        self.browse(Self::browse_url(page, Some(query), &params)?)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let data = self.data(&manga).await?;
        let people = data.people();
        let tags = data.tags();
        let mut details = data.manga.to_s_manga(people.as_ref(), Some(&tags));
        details.initialized = true;
        let timestamp = manga
            .memo
            .get("updateAt")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let mut chapters: Vec<SChapter> = data
            .chapters
            .iter()
            .map(|chapter| chapter.to_s_chapter(&manga.url, timestamp))
            .collect();
        chapters.reverse();
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/mangas/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                let cid = chapter
                    .memo
                    .get("cid")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                Some(format!("{BASE_URL}/mangas/{cid}/read/{}", chapter.url))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let cid = chapter
            .memo
            .get("cid")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let url = format!("{BASE_URL}/api/pages/mangas/reader/{cid}/{}", chapter.url);
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?;
        if !(200..300).contains(&response.code) {
            if response.code == 401 {
                return Err(SourceError::Other(
                    "java.lang.Exception: 请先在 WebView 中登录".to_owned(),
                ));
            }
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        let value: Value = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let pages = value
            .get("manifest")
            .and_then(|manifest| manifest.get("pages"))
            .and_then(Value::as_array)
            .ok_or_else(|| SourceError::Other("missing pages".to_owned()))?;
        pages
            .iter()
            .enumerate()
            .map(|(index, page)| {
                let pid = page.get("id").and_then(Value::as_str).unwrap_or_default();
                let mime = page
                    .get("mime_type")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                Ok(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(format!(
                        "{BASE_URL}/api/v3/reader/mangas/{cid}/chapters/{}/pages/{pid}/content#{mime}",
                        chapter.url
                    )),
                    music_key: None,
                })
            })
            .collect()
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_encrypted(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_values_use_the_selected_field_and_direction() {
        assert_eq!(sort_value(&[]), "latest_chapter_at:desc");
        let change = FilterChange {
            position: 0,
            sort_state: Some(SortSelection {
                index: 3,
                ascending: true,
            }),
            ..FilterChange::default()
        };
        assert_eq!(sort_value(&[change]), "publication_date:asc");
    }

    #[test]
    fn select_values_map_states_to_api_values() {
        assert_eq!(select_value(&[], 1, REGION_VALUES), "");
        let change = FilterChange {
            position: 5,
            select_state: Some(2),
            ..FilterChange::default()
        };
        assert_eq!(select_value(&[change], 5, MAGAZINE_VALUES), "10752");
    }

    #[test]
    fn covers_get_the_image_base_url_when_relative() {
        let covers = vec![serde_json::json!({"media": {"src": "images/a.webp"}})];
        assert_eq!(
            cover_url(&covers).as_deref(),
            Some("https://imagesp.yurari.moe/images/a.webp")
        );
        let covers = vec![serde_json::json!({"media": {"src": "https://cdn/a.webp"}})];
        assert_eq!(cover_url(&covers).as_deref(), Some("https://cdn/a.webp"));
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
