use ext_common::api::{SChapter, SManga};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use serde::Deserialize;
use serde_json::{Map, Value};
use url::Url;

const DRM_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'\x5c')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

pub(crate) const COVER_DESKTOP: &str = "cover_url";
pub(crate) const COVER_MOBILE: &str = "cover_mobile_url";

#[derive(Deserialize)]
pub(crate) struct MangaListResponse {
    pub data: Vec<MangaListItem>,
    #[serde(rename = "_metadata")]
    pub metadata: PaginationMetadata,
}

#[derive(Deserialize)]
pub(crate) struct PaginationMetadata {
    #[serde(rename = "current_page")]
    pub current_page: i32,
    #[serde(rename = "total_pages")]
    pub total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct MangaListItem {
    id: i64,
    name: String,
    #[serde(rename = "cover_url")]
    cover_url: String,
    #[serde(rename = "cover_mobile_url", default)]
    cover_mobile_url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct MangaDetailResponse {
    pub data: MangaDetailDto,
}

#[derive(Deserialize)]
pub(crate) struct MangaDetailDto {
    panorama_url: Option<String>,
    panorama_mobile_url: Option<String>,
    #[serde(default)]
    titles: Vec<AuthorDto>,
    official_url: Option<String>,
    views_count: Option<i64>,
    #[serde(default)]
    is_nsfw: bool,
    team: Option<AuthorDto>,
    id: i64,
    name: String,
    #[serde(rename = "cover_url")]
    cover_url: String,
    #[serde(rename = "cover_mobile_url", default)]
    cover_mobile_url: Option<String>,
    #[serde(default)]
    author: Option<AuthorDto>,
    #[serde(rename = "full_description", default)]
    full_description: Option<String>,
    tags: Vec<MangaTagDto>,
}

#[derive(Deserialize)]
pub(crate) struct AuthorDto {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct MangaTagDto {
    #[serde(default)]
    slug: String,
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterListResponse {
    pub data: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    order: Option<i64>,
    views_count: Option<i64>,
    id: i64,
    number: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(rename = "created_at", default)]
    created_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterReaderResponse {
    pub data: ChapterReaderDto,
}

#[derive(Deserialize)]
pub(crate) struct ChapterReaderDto {
    pub pages: Vec<ChapterPageDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterPageDto {
    pub order: i32,
    #[serde(rename = "image_url")]
    image_url: String,
    #[serde(rename = "drm_data", default)]
    drm_data: Option<String>,
}

fn cover(desktop: &str, mobile: Option<&str>, use_mobile: bool) -> String {
    let picked = if use_mobile {
        mobile.unwrap_or(desktop)
    } else {
        desktop
    };
    normalize_storage_url(picked)
}

pub(crate) fn normalize_storage_url(value: &str) -> String {
    let Ok(mut url) = Url::parse(value) else {
        return value.to_owned();
    };
    let replacement = match url.host_str() {
        Some("storage-ct.lrclib.net") => "storage-bravo.cuutruyen.net",
        Some("storage-ct-riften.site") => "storage-charlie.cuutruyen.net",
        _ => return value.to_owned(),
    };
    if url.set_host(Some(replacement)).is_err() {
        return value.to_owned();
    }
    url.to_string()
}

impl MangaListItem {
    pub(crate) fn to_smanga(&self, use_mobile_cover: bool) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.name.clone()),
            thumbnail_url: Some(cover(
                &self.cover_url,
                self.cover_mobile_url.as_deref(),
                use_mobile_cover,
            )),
            ..SManga::default()
        }
    }
}

impl MangaDetailDto {
    pub(crate) fn teams(&self) -> Vec<String> {
        self.team
            .iter()
            .map(|v| v.name.clone())
            .filter(|v| !v.trim().is_empty())
            .collect()
    }
    pub(crate) fn to_smanga(&self, use_mobile_cover: bool) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.name.clone()),
            thumbnail_url: Some(cover(
                &self.cover_url,
                self.cover_mobile_url.as_deref(),
                use_mobile_cover,
            )),
            author: self.author.as_ref().map(|author| author.name.clone()),
            alt_titles: {
                let mut seen = std::collections::HashSet::new();
                self.titles
                    .iter()
                    .map(|t| t.name.trim())
                    .filter(|s| {
                        !s.is_empty()
                            && s.to_lowercase() != self.name.trim().to_lowercase()
                            && seen.insert(*s)
                    })
                    .map(str::to_owned)
                    .collect()
            },
            banner: self
                .panorama_mobile_url
                .as_deref()
                .filter(|_| use_mobile_cover)
                .or(self.panorama_url.as_deref())
                .filter(|s| !s.trim().is_empty())
                .map(normalize_storage_url),
            genres: self.tags.iter().map(|t| t.name.clone()).collect(),
            original_language: self
                .tags
                .iter()
                .find_map(|t| ext_common::metadata::comic_type_language(&t.slug))
                .map(str::to_owned),
            content_rating: (self.is_nsfw || self.tags.iter().any(|t| t.slug == "nsfw"))
                .then_some(ext_common::api::ContentRating::Adults),
            stats: ext_common::api::MangaStats {
                views: self.views_count,
                ..Default::default()
            },
            external_links: self
                .official_url
                .iter()
                .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
                .map(|url| ext_common::api::ExternalLink {
                    label: "Official".into(),
                    url: url.clone(),
                    language: None,
                })
                .collect(),
            extra_info: [("Nhóm dịch", self.teams().pop())]
                .into_iter()
                .filter_map(|(label, value)| {
                    value
                        .filter(|s| !s.trim().is_empty())
                        .map(|value| ext_common::api::ExtraInfo {
                            label: label.into(),
                            value,
                        })
                })
                .collect(),
            genre: Some(
                self.tags
                    .iter()
                    .map(|tag| tag.name.clone())
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            description: self.full_description.as_deref().and_then(to_plain_text),
            status: self.status(),
            initialized: true,
            ..SManga::default()
        }
    }

    fn status(&self) -> i32 {
        if self.tags.iter().all(|t| t.slug.is_empty()) {
            let has_name = |needle: &str| {
                self.tags
                    .iter()
                    .any(|t| t.name.to_lowercase().contains(needle))
            };
            return if has_name("tạm ngưng") {
                3
            } else if has_name("hoàn thành") {
                2
            } else {
                1
            };
        }
        let has = |slug: &str| self.tags.iter().any(|t| t.slug == slug);
        if has("tam-ngung") {
            6
        } else if has("da-hoan-thanh") || has("oneshot") {
            2
        } else {
            i32::from(has("dang-tien-hanh"))
        }
    }
}

pub(crate) fn to_plain_text(html: &str) -> Option<String> {
    let fragment = scraper::Html::parse_fragment(html);
    let mut text = String::new();
    append_whole_text(fragment.root_element(), &mut text);
    (!text.is_empty()).then_some(text)
}

fn append_whole_text(el: scraper::ElementRef<'_>, out: &mut String) {
    for child in el.children() {
        match child.value() {
            scraper::Node::Text(text) => out.push_str(&text.text),
            scraper::Node::Element(element) if element.name() == "br" => out.push('\n'),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => {}
        }
        if let Some(child_el) = scraper::ElementRef::wrap(child) {
            append_whole_text(child_el, out);
        }
    }
}

impl ChapterDto {
    pub(crate) fn sort_order(&self) -> i64 {
        self.order.unwrap_or(self.id)
    }
    pub(crate) fn to_schapter(&self, manga_id: &str) -> SChapter {
        let mut name = format!("Chương {}", self.number);
        if let Some(suffix) = self.name.as_deref().filter(|name| !name.is_empty()) {
            name.push(' ');
            name.push_str(suffix);
        }
        let mut memo = Map::new();
        memo.insert("mangaId".to_owned(), Value::String(manga_id.to_owned()));
        SChapter {
            url: self.id.to_string(),
            number: Some(ext_common::metadata::chapter_number_string(
                self.number.parse::<f64>().unwrap_or(f64::NAN),
            )),
            stats: ext_common::api::ChapterStats {
                views: self.views_count,
                likes: None,
            },
            name,
            memo,
            date_upload: self
                .created_at
                .as_deref()
                .and_then(|created| chrono::DateTime::parse_from_rfc3339(created).ok())
                .map_or(0, |date| date.timestamp_millis()),
            ..SChapter::default()
        }
    }
}

impl ChapterPageDto {
    pub(crate) fn image_url_with_drm(&self) -> String {
        let normalized = normalize_storage_url(&self.image_url);
        let Some(drm) = self
            .drm_data
            .as_deref()
            .filter(|drm| !drm.trim().is_empty())
        else {
            return normalized;
        };
        let encoded = utf8_percent_encode(drm, DRM_ENCODE_SET);
        format!("{normalized}#drm_data={encoded}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_hosts_are_rewritten_to_the_current_cdn() {
        assert_eq!(
            normalize_storage_url("https://storage-ct.lrclib.net/file/a.jpg"),
            "https://storage-bravo.cuutruyen.net/file/a.jpg"
        );
        assert_eq!(
            normalize_storage_url("https://storage-ct-riften.site/file/a.jpg"),
            "https://storage-charlie.cuutruyen.net/file/a.jpg"
        );
        assert_eq!(
            normalize_storage_url("https://storage-bravo.cuutruyen.net/file/a.jpg"),
            "https://storage-bravo.cuutruyen.net/file/a.jpg"
        );
    }

    #[test]
    fn descriptions_keep_the_whole_text_with_breaks_as_newlines() {
        assert_eq!(
            to_plain_text("<p>first</p><p>second<br>third</p>").as_deref(),
            Some(
                "firstsecond
third"
            )
        );
        assert_eq!(to_plain_text(""), None);
        assert_eq!(to_plain_text("<p></p>"), None);
    }

    #[test]
    fn chapter_names_join_the_number_and_the_optional_title() {
        let chapter: ChapterDto = serde_json::from_str(r#"{"id":7,"number":"144"}"#).unwrap();
        let parsed = chapter.to_schapter("152");
        assert_eq!(parsed.url, "7");
        assert_eq!(parsed.name, "Chương 144");
        assert_eq!(
            parsed.memo.get("mangaId").and_then(Value::as_str),
            Some("152")
        );
        let titled: ChapterDto =
            serde_json::from_str(r#"{"id":8,"number":"143","name":"Extra"}"#).unwrap();
        assert_eq!(titled.to_schapter("152").name, "Chương 143 Extra");
    }

    #[test]
    fn page_urls_carry_the_drm_fragment() {
        let page: ChapterPageDto = serde_json::from_str(
            r#"{"order":0,"image_url":"https://storage-ct.lrclib.net/file/a.jpg","drm_data":"AB\r\nCD\n"}"#,
        )
        .unwrap();
        assert_eq!(
            page.image_url_with_drm(),
            "https://storage-bravo.cuutruyen.net/file/a.jpg#drm_data=AB%0D%0ACD%0A"
        );
        let plain: ChapterPageDto =
            serde_json::from_str(r#"{"order":0,"image_url":"https://a.b/c.jpg"}"#).unwrap();
        assert_eq!(plain.image_url_with_drm(), "https://a.b/c.jpg");
    }

    #[test]
    fn statuses_come_from_the_tag_names() {
        let detail = |tags: &str| -> MangaDetailDto {
            serde_json::from_str(&format!(
                r#"{{"id":1,"name":"N","cover_url":"https://a.b/c.jpg","tags":{tags}}}"#
            ))
            .unwrap()
        };
        assert_eq!(detail(r#"[{"name":"hoàn thành"}]"#).status(), 2);
        assert_eq!(detail(r#"[{"name":"tạm ngưng"}]"#).status(), 3);
        assert_eq!(detail(r#"[{"name":"hành động"}]"#).status(), 1);
    }
}
