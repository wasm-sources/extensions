use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use url::Url;

#[derive(Deserialize)]
pub(crate) struct SeriesResponse {
    pub items: Vec<Item>,
    page: i32,
    #[serde(rename = "totalPages")]
    total_pages: i32,
}

impl SeriesResponse {
    #[must_use]
    pub(crate) fn has_next_page(&self) -> bool {
        self.page < self.total_pages
    }
}

#[derive(Deserialize)]
pub(crate) struct Item {
    slug: String,
    title: String,
    #[serde(rename = "coverImageUrl")]
    cover_image_url: Option<String>,
}

impl Item {
    #[must_use]
    pub(crate) fn to_smanga(&self, base: &Url) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: resolve(base, self.cover_image_url.as_deref()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct DetailsResponse {
    title: String,
    #[serde(rename = "alternativeTitles")]
    alternative_titles: Option<Vec<String>>,
    synopsis: Option<String>,
    #[serde(rename = "coverImageUrl")]
    cover_image_url: Option<String>,
    status: Option<String>,
    genres: Option<Vec<Info>>,
    authors: Option<Vec<Info>>,
    artists: Option<Vec<Info>>,
}

impl DetailsResponse {
    #[must_use]
    pub(crate) fn to_smanga(&self, base: &Url) -> SManga {
        let mut description = self.synopsis.clone().unwrap_or_default();
        if let Some(alternatives) = self
            .alternative_titles
            .as_ref()
            .filter(|titles| !titles.is_empty())
        {
            description.push_str("\n\nAlternative Titles:\n");
            description.push_str(
                &alternatives
                    .iter()
                    .map(|title| format!("- {title}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        SManga {
            url: String::new(),
            title: Some(self.title.clone()),
            thumbnail_url: resolve(base, self.cover_image_url.as_deref()),
            artist: join_names(self.artists.as_deref()),
            author: join_names(self.authors.as_deref()),
            alt_titles: self.alternative_titles.clone().unwrap_or_default(),
            description: Some(description),
            genre: join_names(self.genres.as_deref()),
            status: match self.status.as_deref().map(str::to_lowercase).as_deref() {
                Some("on_going") => 1,
                Some("completed") => 2,
                _ => 0,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Info {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterResponse {
    pub items: Vec<ChapterItem>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterItem {
    #[serde(rename = "number")]
    number: String,
    title: Option<String>,
    slug: String,
    #[serde(rename = "publishedAt")]
    published_at: Option<String>,
    #[serde(rename = "coinPrice")]
    coin_price: Option<i32>,
    purchased: Option<bool>,
}

#[derive(Deserialize)]
pub(crate) struct TokenResponse {
    pub token: String,
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
}

#[derive(Deserialize)]
pub(crate) struct ViewerResponse {
    pub chapter: Chapter,
    #[serde(rename = "hasAccess")]
    pub has_access: bool,
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    pub id: i32,
    pub scrambled: bool,
    pub pages: Vec<ReaderPage>,
}

#[derive(Deserialize)]
pub(crate) struct ReaderPage {
    pub position: i32,
    pub url: String,
    pub mime: String,
}

#[derive(Deserialize)]
pub(crate) struct PageKeys {
    #[serde(rename = "chapterKeyB64")]
    pub chapter_key_b64: String,
    #[serde(rename = "gridSize")]
    pub grid_size: i32,
    #[serde(rename = "sessionDefault", default)]
    pub session_default: bool,
}

#[derive(Deserialize)]
pub(crate) struct OpenResponse {
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(rename = "payloadA")]
    pub payload_a: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct DrmResponse {
    #[serde(rename = "payloadB")]
    pub payload_b: Option<String>,
}

impl ChapterItem {
    #[must_use]
    pub(crate) fn is_locked(&self) -> bool {
        self.purchased == Some(false) && self.coin_price != Some(0)
    }

    #[must_use]
    pub(crate) fn to_schapter(&self, manga_slug: &str) -> SChapter {
        let lock = if self.is_locked() { "\u{1f512} " } else { "" };
        let valid_title = match self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty() && *title != "null")
            .filter(|title| *title != self.number)
        {
            Some(title) => format!("Chapter {} - {title}", self.number),
            None => format!("Chapter {}", self.number),
        };
        SChapter {
            url: format!("{manga_slug}/{}", self.slug),
            name: format!("{lock}{valid_title}"),
            number: self
                .number
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .map(ext_common::metadata::chapter_number_string),
            content_access: if self.is_locked() {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            chapter_number: self.number.parse::<f32>().unwrap_or(-1.0),
            scanlator: None,
            date_upload: self
                .published_at
                .as_deref()
                .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
                .map_or(0, |date| date.timestamp_millis()),
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

fn join_names(items: Option<&[Info]>) -> Option<String> {
    items.map(|items| {
        items
            .iter()
            .map(|info| info.name.clone())
            .collect::<Vec<_>>()
            .join(", ")
    })
}

fn resolve(base: &Url, value: Option<&str>) -> Option<String> {
    value.and_then(|value| base.join(value).ok().map(Into::into))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://philiascans.org").expect("base")
    }

    #[test]
    fn item_resolves_relative_cover() {
        let item: Item =
            serde_json::from_str(r#"{"slug":"s","title":"T","coverImageUrl":"/api/media/a.webp"}"#)
                .expect("item");
        let manga = item.to_smanga(&base());
        assert_eq!(manga.url, "s");
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://philiascans.org/api/media/a.webp")
        );
    }

    #[test]
    fn item_keeps_null_cover() {
        let item: Item =
            serde_json::from_str(r#"{"slug":"s","title":"T","coverImageUrl":null}"#).expect("item");
        assert_eq!(item.to_smanga(&base()).thumbnail_url, None);
    }

    #[test]
    fn chapter_names_and_lock_prefix() {
        let item: ChapterItem = serde_json::from_str(
            r#"{"number":"9","title":null,"slug":"chapter-9","publishedAt":"2026-11-23T03:14:03.383Z","coinPrice":100,"purchased":false}"#,
        )
        .expect("chapter");
        let chapter = item.to_schapter("manga");
        assert_eq!(chapter.url, "manga/chapter-9");
        assert_eq!(chapter.name, "\u{1f512} Chapter 9");
        assert_eq!(chapter.chapter_number, 9.0);
        assert_eq!(chapter.date_upload, 1_795_403_643_383);
    }

    #[test]
    fn free_chapter_is_not_locked() {
        let item: ChapterItem = serde_json::from_str(
            r#"{"number":"1","title":"Start","slug":"chapter-1","coinPrice":0,"purchased":false}"#,
        )
        .expect("chapter");
        assert!(!item.is_locked());
        assert_eq!(item.to_schapter("m").name, "Chapter 1 - Start");
    }

    #[test]
    fn details_build_the_description() {
        let details: DetailsResponse = serde_json::from_str(
            r#"{"title":"T","alternativeTitles":["A","B"],"synopsis":"S","coverImageUrl":null,"status":"COMPLETED","genres":[{"name":"Drama"}],"authors":[{"name":"X"},{"name":"Y"}],"artists":null}"#,
        )
        .expect("details");
        let manga = details.to_smanga(&base());
        assert_eq!(
            manga.description.as_deref(),
            Some("S\n\nAlternative Titles:\n- A\n- B")
        );
        assert_eq!(manga.author.as_deref(), Some("X, Y"));
        assert_eq!(manga.artist, None);
        assert_eq!(manga.status, 2);
    }
}
