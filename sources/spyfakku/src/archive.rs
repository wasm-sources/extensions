use crate::SpyFakku;
use chrono::{Duration, NaiveDateTime};
use ext_common::{
    api::{MangaUpdate, MangasPage, SChapter, SManga, SourceError, UpdateStrategy},
    markdown::MarkdownDescription,
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct Library {
    archives: Vec<Listing>,
    page: i64,
    limit: i64,
    total: i64,
}
#[derive(Deserialize)]
struct Listing {
    id: i64,
    #[serde(flatten)]
    archive: Archive,
}
#[derive(Deserialize)]
struct Tag {
    namespace: String,
    name: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Archive {
    pub hash: String,
    pub pages: i32,
    title: String,
    thumbnail: i32,
    description: Option<String>,
    released_at: Option<String>,
    created_at: Option<String>,
    tags: Option<Vec<Tag>>,
    #[serde(default)]
    size: u64,
}

fn fallback(body: &[u8]) -> Option<Archive> {
    let root: Value = serde_json::from_slice(body).ok()?;
    let data = root
        .pointer("/nodes")
        .unwrap_or(&serde_json::Value::Null)
        .as_array()?
        .last()?["data"]
        .as_array()?;
    let indices = data.get(1)?.as_object()?;
    let mut fields = serde_json::Map::new();
    for key in [
        "hash",
        "title",
        "thumbnail",
        "description",
        "releasedAt",
        "createdAt",
        "size",
        "pages",
        "tags",
    ] {
        let index = usize::try_from(indices.get(key)?.as_u64()?).ok()?;
        fields.insert(key.to_owned(), data.get(index)?.clone());
    }
    for tag in fields.get_mut("tags")?.as_array_mut()? {
        let index = usize::try_from(tag.as_u64()?).ok()?;
        *tag = json!({"namespace":data.get(index.checked_add(2)?)?,"name":data.get(index.checked_add(3)?)?});
    }
    serde_json::from_value(Value::Object(fields)).ok()
}

fn size(bytes: u64) -> String {
    let (scale, unit) = match bytes {
        300_000_000..=u64::MAX => (1_000_000_000, "GB"),
        100_000..=299_999_999 => (1_000_000, "MB"),
        1000..=99_999 => (1000, "kB"),
        _ => return format!("{bytes} B"),
    };
    let hundredths = (u128::from(bytes) * 100 + scale / 2) / scale;
    format!("{}.{:02} {unit}", hundredths / 100, hundredths % 100)
}

impl Archive {
    fn names(&self, namespace: &str) -> Vec<&str> {
        self.tags
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|t| t.namespace == namespace)
            .map(|t| t.name.as_str())
            .collect()
    }

    fn title(&self) -> String {
        let group = |ns| {
            self.names(ns)
                .into_iter()
                .filter(|s| !s.trim().is_empty())
                .collect::<Vec<_>>()
                .join(" & ")
        };
        let artist = group("artist");
        let circle = group("circle");
        let magazine = group("magazine");
        let mut title = match (circle.is_empty(), artist.is_empty()) {
            (false, false) => format!("[{circle} ({artist})] "),
            (false, true) => format!("[{circle}] "),
            (true, false) => format!("[{artist}] "),
            (true, true) => String::new(),
        };
        title.push_str(&self.title);
        if !magazine.is_empty() {
            title.push_str(" (");
            title.push_str(&magazine);
            title.push(')');
        }
        title
    }

    fn manga(&self, url: String, full: bool) -> SManga {
        SManga {
            url,
            title: Some(if full {
                self.title()
            } else {
                self.title.clone()
            }),
            thumbnail_url: Some(format!(
                "http://127.0.0.1/image/{}/{}?type=cover",
                self.hash, self.thumbnail
            )),
            artist: self.tags.as_ref().map(|_| self.names("artist").join(", ")),
            author: self.tags.as_ref().map(|_| self.names("circle").join(", ")),
            genre: Some(self.names("tag").join(", ")),
            status: 2,
            ..SManga::default()
        }
    }

    fn update(&self, path: &str, full: bool) -> MangaUpdate {
        let url = if path.contains('&') {
            path.to_owned()
        } else {
            format!("{path}?{}&hash={}", self.pages, self.hash)
        };
        let mut manga = self.manga(url.clone(), full);
        let released = self
            .released_at
            .as_deref()
            .and_then(|s| NaiveDateTime::parse_from_str(s.get(..19)?, "%Y-%m-%dT%H:%M:%S").ok());
        let added = self
            .created_at
            .as_deref()
            .and_then(|s| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").ok());
        let mut text = MarkdownDescription::default();
        if let Some(description) = &self.description {
            text.description_text(description);
        }
        for (ns, label) in [
            ("circle", "Circles"),
            ("publisher", "Publishers"),
            ("magazine", "Magazines"),
            ("event", "Events"),
            ("parody", "Parodies"),
        ] {
            text.field(label, Some(&self.names(ns).join(", ")));
        }
        text.field("Pages", Some(&self.pages.to_string()));
        for (label, date) in [("Released", released), ("Added", added)] {
            if let Some(date) = date
                .filter(|d| d.and_utc().timestamp() != 0)
                .and_then(|d| d.checked_add_signed(Duration::hours(7)))
            {
                text.field(
                    label,
                    Some(&date.format("%A, %-d %b %Y %H:%M (WIB)").to_string()),
                );
            }
        }
        text.field("Size", Some(&size(self.size)));
        manga.description = text.build();
        let mut extra_info = Vec::new();
        for (ns, label) in [
            ("circle", "Circles"),
            ("publisher", "Publishers"),
            ("magazine", "Magazines"),
            ("event", "Events"),
            ("parody", "Parodies"),
        ] {
            let values = self.names(ns);
            if !values.is_empty() {
                extra_info.push(ext_common::api::ExtraInfo {
                    label: label.to_owned(),
                    value: values.join(", "),
                });
            }
        }
        extra_info.push(ext_common::api::ExtraInfo {
            label: "Pages".to_owned(),
            value: self.pages.to_string(),
        });
        for (label, date) in [("Released", released), ("Added", added)] {
            if let Some(date) = date
                .filter(|d| d.and_utc().timestamp() != 0)
                .and_then(|d| d.checked_add_signed(Duration::hours(7)))
            {
                extra_info.push(ext_common::api::ExtraInfo {
                    label: label.to_owned(),
                    value: date.format("%A, %-d %b %Y %H:%M (WIB)").to_string(),
                });
            }
        }
        extra_info.push(ext_common::api::ExtraInfo {
            label: "Size".to_owned(),
            value: size(self.size),
        });
        manga.extra_info = extra_info;
        if self.names("artist").is_empty() {
            manga.artist = None;
        }
        if self.names("circle").is_empty() {
            manga.author.clone_from(&manga.artist);
        }
        manga.initialized = true;
        manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
        let chapter = SChapter {
            url,
            name: "Chapter".into(),
            chapter_number: -1.0,
            date_upload: released.map_or(0, |d| d.and_utc().timestamp_millis()),
            ..SChapter::default()
        };
        MangaUpdate {
            manga,
            chapters: vec![chapter],
            related: None,
        }
    }
}

impl SpyFakku {
    pub(super) async fn library(&self, params: &str) -> Result<MangasPage, SourceError> {
        let response = self
            .get(&format!("{}/api/library?{params}", self.base()), false)
            .await?
            .success()?;
        let library: Library = serde_json::from_slice(&response.body)
            .map_err(|e| SourceError::Other(e.to_string()))?;
        let full = self.full_title();
        let mangas = library
            .archives
            .into_iter()
            .map(|Listing { id, archive }| {
                archive.manga(
                    format!("/g/{id}?{}&hash={}", archive.pages, archive.hash),
                    full,
                )
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: library.page.saturating_mul(library.limit) < library.total,
        })
    }

    pub(super) async fn archive(&self, url: &str, action: &str) -> Result<Archive, SourceError> {
        let mut path = url.split('?').next().unwrap_or_default().to_owned();
        if let Some((id, _)) = path
            .strip_prefix("/archive/")
            .and_then(|s| s.split_once('/'))
            && !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
        {
            path = format!("/g/{id}");
        }
        let base = self.base();
        let response = self.get(&format!("{base}/api{path}"), false).await?;
        if response.is_success() {
            return serde_json::from_slice(&response.body)
                .map_err(|e| SourceError::Other(e.to_string()));
        }
        for _ in 0..3 {
            if let Ok(response) = self.get(&format!("{base}{path}/__data.json"), false).await
                && response.is_success()
                && let Some(archive) = fallback(&response.body)
            {
                return Ok(archive);
            }
        }
        Err(SourceError::Other(format!("Failed to fetch {action}")))
    }

    pub(super) async fn details(&self, url: &str) -> Result<MangaUpdate, SourceError> {
        Ok(self
            .archive(url, "details")
            .await?
            .update(url, self.full_title()))
    }
}
