use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};
use scraper::Html;
use serde::Deserialize;
use serde_json::{Map, Value};

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

#[derive(Deserialize)]
pub(crate) struct GraphQlEnvelope<T> {
    pub data: Option<T>,
    #[serde(default)]
    pub errors: Vec<GraphQlError>,
}

#[derive(Deserialize)]
pub(crate) struct GraphQlError {
    pub message: String,
}

#[derive(Deserialize)]
pub(crate) struct RankingResponse {
    #[serde(rename = "storeLatestWeeklySalesRankings")]
    pub rankings: Vec<StoreLatestWeeklySalesRanking>,
}

#[derive(Deserialize)]
pub(crate) struct StoreLatestWeeklySalesRanking {
    #[serde(default)]
    pub ranking: Vec<Ranking>,
}

#[derive(Deserialize)]
pub(crate) struct Ranking {
    #[serde(rename = "titleId")]
    pub title_id: i64,
    pub title: Title,
}

#[derive(Deserialize)]
pub(crate) struct Title {
    #[serde(rename = "titleName")]
    pub title_name: String,
    #[serde(rename = "compressedTitleThumbnailPath")]
    pub thumbnail: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct LatestResponse {
    #[serde(rename = "newArrivalContents", default)]
    pub contents: Vec<Hit>,
}

#[derive(Deserialize)]
pub(crate) struct SearchResponse {
    #[serde(default)]
    pub hits: Vec<Hit>,
    pub page: i64,
    #[serde(rename = "nbPages")]
    pub pages: i64,
}

#[derive(Deserialize)]
pub(crate) struct Hit {
    #[serde(rename = "titleId")]
    pub title_id: i64,
    #[serde(rename = "contentName", alias = "titleName")]
    pub title_name: String,
    #[serde(
        rename = "compressedContentThumbnailPath",
        alias = "compressedTitleThumbnailPath"
    )]
    pub thumbnail: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct DetailsResponse {
    #[serde(rename = "bookTitle")]
    pub title: BookTitle,
    #[serde(rename = "bookContents", default)]
    pub contents: Vec<BookContent>,
}

#[derive(Deserialize)]
pub(crate) struct BookTitle {
    #[serde(rename = "titleName")]
    pub title_name: String,
    #[serde(rename = "titleNameKana")]
    pub title_name_kana: Option<String>,
    #[serde(rename = "compressedTitleThumbnailPath")]
    pub thumbnail: Option<String>,
    #[serde(rename = "publisherName")]
    pub publisher_name: Option<String>,
    #[serde(rename = "magazineName")]
    pub magazine_name: Option<String>,
    #[serde(rename = "longDescription")]
    pub long_description: Option<String>,
    #[serde(rename = "authorNames")]
    pub author_names: Option<Vec<String>>,
    pub genres: Option<Vec<Genre>>,
    #[serde(rename = "hasLastVolume")]
    pub has_last_volume: Option<bool>,
}

#[derive(Deserialize)]
pub(crate) struct Genre {
    pub genre: Option<GenreName>,
}

#[derive(Deserialize)]
pub(crate) struct GenreName {
    pub name: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct BookContent {
    #[serde(rename = "distributionId")]
    pub distribution_id: String,
    #[serde(rename = "contentName")]
    pub content_name: String,
    #[serde(rename = "volumeNo")]
    pub volume_no: Option<i32>,
    #[serde(rename = "salesStartAt")]
    pub sales_start_at: Option<String>,
    #[serde(rename = "sampleDistributionId")]
    pub sample_distribution_id: Option<String>,
    #[serde(rename = "limitedReadPeriodBookContent")]
    pub limited_read: Option<LimitedRead>,
    #[serde(rename = "isPurchased")]
    pub is_purchased: Option<bool>,
    #[serde(rename = "currentPrice")]
    pub current_price: Option<i64>,
}

#[derive(Deserialize)]
pub(crate) struct LimitedRead {
    #[serde(rename = "distributionId")]
    pub distribution_id: String,
}

impl BookContent {
    fn is_free(&self) -> bool {
        self.is_purchased == Some(true)
            || self.limited_read.is_some()
            || self.current_price == Some(0)
    }

    pub(crate) fn is_locked(&self) -> bool {
        !self.is_free()
            && self
                .sample_distribution_id
                .as_deref()
                .is_none_or(str::is_empty)
    }

    pub(crate) fn is_preview(&self) -> bool {
        !self.is_free()
            && self
                .sample_distribution_id
                .as_deref()
                .is_some_and(|id| !id.is_empty())
    }
}

#[derive(Deserialize)]
pub(crate) struct ViewerResponse {
    #[serde(rename = "contentId")]
    pub content_id: String,
    #[serde(rename = "contentType")]
    pub content_type: String,
}

#[derive(Deserialize)]
pub(crate) struct AccessResponse {
    pub url: String,
    pub token: String,
}

#[derive(Deserialize)]
pub(crate) struct MdPackage {
    #[serde(default)]
    pub spine: Vec<SpineItem>,
}

#[derive(Deserialize)]
pub(crate) struct SpineItem {
    pub href: String,
}

pub(crate) fn ranking_to_manga(ranking: &Ranking) -> SManga {
    SManga {
        url: ranking.title_id.to_string(),
        title: Some(ranking.title.title_name.clone()),
        thumbnail_url: ranking.title.thumbnail.clone(),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn hit_to_manga(hit: &Hit) -> SManga {
    SManga {
        url: hit.title_id.to_string(),
        title: Some(hit.title_name.clone()),
        thumbnail_url: hit.thumbnail.clone(),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn title_to_manga(title: &BookTitle) -> SManga {
    let mut description = String::new();
    if let Some(long) = title.long_description.as_deref() {
        description.push_str(&html_text(long));
    }
    if let Some(kana) = title
        .title_name_kana
        .as_deref()
        .filter(|kana| !kana.is_empty())
    {
        description.push_str("\n\nAlternative Title: ");
        description.push_str(kana);
    }
    if let Some(publisher) = title
        .publisher_name
        .as_deref()
        .filter(|publisher| !publisher.is_empty())
    {
        description.push_str("\n\nPublisher: ");
        description.push_str(publisher);
    }
    if let Some(magazine) = title
        .magazine_name
        .as_deref()
        .filter(|magazine| !magazine.is_empty())
    {
        description.push_str("\n\nMagazine: ");
        description.push_str(magazine);
    }
    let genre = title
        .genres
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter_map(|genre| genre.genre.as_ref()?.name.clone())
        .collect::<Vec<_>>()
        .join(", ");
    SManga {
        url: String::new(),
        title: Some(title.title_name.clone()),
        thumbnail_url: title.thumbnail.clone(),
        artist: None,
        author: title.author_names.as_ref().map(|names| names.join(", ")),
        alt_titles: title.title_name_kana.clone().into_iter().collect(),
        extra_info: [
            ("Publisher", title.publisher_name.clone()),
            ("Magazine", title.magazine_name.clone()),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            value
                .filter(|v| !v.trim().is_empty())
                .map(|value| ext_common::api::ExtraInfo {
                    label: label.into(),
                    value,
                })
        })
        .collect(),
        description: Some(description),
        genre: Some(genre),
        status: if title.has_last_volume == Some(true) {
            STATUS_COMPLETED
        } else {
            STATUS_ONGOING
        },
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn content_to_chapter(content: &BookContent, date_upload: i64) -> SChapter {
    let prefix = if content.is_locked() {
        "🔒 "
    } else if content.is_preview() {
        "🔒 (Preview) "
    } else {
        ""
    };
    let readable_id = content
        .limited_read
        .as_ref()
        .map(|limited| limited.distribution_id.clone())
        .or_else(|| {
            content
                .is_preview()
                .then(|| content.sample_distribution_id.clone())
                .flatten()
        });
    let mut memo: Map<String, Value> = Map::new();
    if let Some(id) = readable_id {
        memo.insert("distributionId".to_owned(), Value::String(id));
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    let chapter_number = content.volume_no.map_or(-1.0, |volume| volume as f32);
    SChapter {
        content_access: if content.is_locked() || content.is_preview() {
            ext_common::api::ContentAccess::Locked
        } else {
            ext_common::api::ContentAccess::Open
        },
        volume: content.volume_no.map(|n| n.to_string()),
        url: content.distribution_id.clone(),
        name: format!("{prefix}{}", content.content_name),
        chapter_number,
        scanlator: None,
        date_upload,
        memo,
        ..Default::default()
    }
}

pub(crate) fn parse_json<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T, SourceError> {
    serde_json::from_slice(body).map_err(|error| SourceError::Other(error.to_string()))
}

fn html_text(html: &str) -> String {
    let document = Html::parse_fragment(html);
    let mut out = String::new();
    walk(&document, &mut out);
    normalise(&out)
}

fn walk(document: &Html, out: &mut String) {
    for node in document.tree.nodes() {
        match node.value() {
            scraper::Node::Text(text) => out.push_str(&text.text),
            scraper::Node::Element(element) => {
                let name = element.name();
                if name == "br" || is_block(name) {
                    out.push(' ');
                }
            }
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::ProcessingInstruction(_) => {}
        }
    }
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "p" | "div"
            | "li"
            | "ul"
            | "ol"
            | "tr"
            | "td"
            | "th"
            | "table"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "blockquote"
            | "pre"
            | "hr"
    )
}

pub(crate) fn normalise(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for ch in text.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{c}') {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_text_keeps_ideographic_spaces_and_turns_breaks_into_spaces() {
        assert_eq!(
            html_text("ピンポーン！\u{3000}いざ。<br>デリから"),
            "ピンポーン！\u{3000}いざ。 デリから"
        );
        assert_eq!(html_text("<p>a</p><p>b</p>"), "a b");
        assert_eq!(html_text("  a\n\t b  "), "a b");
    }

    #[test]
    fn normalise_collapses_ascii_whitespace_only() {
        assert_eq!(normalise(" a \u{3000} b "), "a \u{3000} b");
        assert_eq!(normalise("a\r\n\r\nb"), "a b");
    }

    #[test]
    fn locked_preview_and_free_chapters_are_classified() {
        let mut content = BookContent {
            distribution_id: "main".to_owned(),
            content_name: "Chapter".to_owned(),
            volume_no: Some(3),
            sales_start_at: None,
            sample_distribution_id: None,
            limited_read: None,
            is_purchased: None,
            current_price: Some(500),
        };
        assert!(content.is_locked());
        assert!(!content.is_preview());
        assert_eq!(content_to_chapter(&content, 0).name, "🔒 Chapter");
        content.sample_distribution_id = Some("sample".to_owned());
        assert!(!content.is_locked());
        assert!(content.is_preview());
        let chapter = content_to_chapter(&content, 0);
        assert_eq!(chapter.name, "🔒 (Preview) Chapter");
        assert_eq!(
            chapter.memo.get("distributionId"),
            Some(&Value::from("sample"))
        );
        assert_eq!(chapter.url, "main");
        content.current_price = Some(0);
        let chapter = content_to_chapter(&content, 0);
        assert_eq!(chapter.name, "Chapter");
        assert!((chapter.chapter_number - 3.0).abs() < f32::EPSILON);
        assert!(chapter.memo.is_empty());
    }
}
