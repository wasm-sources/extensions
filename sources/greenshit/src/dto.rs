use chrono::DateTime;
use ext_common::api::{Page, SChapter, SManga};
use serde::{Deserialize, Serialize};

use crate::html::jsoup_fragment_text;

#[derive(Serialize)]
pub(crate) struct LoginRequestDto {
    pub login: String,
    pub senha: String,
    #[serde(rename = "tipo_usuario")]
    pub tipo_usuario: String,
}

#[derive(Deserialize)]
pub(crate) struct LoginResponseDto {
    #[serde(alias = "access_token", alias = "token")]
    pub access_token: String,
    #[serde(rename = "expires_in", default = "default_expires_in")]
    pub expires_in: i64,
}

const fn default_expires_in() -> i64 {
    3600
}

#[derive(Deserialize)]
pub(crate) struct ListDto<T> {
    pub obras: T,
    #[serde(
        default,
        rename = "currentPage",
        alias = "pagina_atual",
        alias = "pagina"
    )]
    pub current_page: Option<i32>,
    #[serde(
        default,
        rename = "totalPages",
        alias = "paginas",
        alias = "totalPaginas"
    )]
    pub total_pages: i32,
}

impl<T> ListDto<T> {
    #[must_use]
    pub(crate) fn has_next_page(&self) -> bool {
        self.total_pages > self.current_page.unwrap_or(0)
    }
}

#[derive(Deserialize)]
pub(crate) struct TagDto {
    #[serde(rename = "tag_nome", default)]
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct GenreTagDto {
    #[serde(rename = "gen_nome", default)]
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct StatusDto {
    #[serde(rename = "stt_nome")]
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterSimpleDto {
    #[serde(rename = "cap_id")]
    pub id: i64,
    #[serde(rename = "cap_nome")]
    pub name: String,
    #[serde(rename = "cap_numero", default)]
    pub number: Option<f32>,
    #[serde(rename = "cap_criado_em", default)]
    pub created_at: Option<String>,
    #[serde(rename = "cap_liberado", default = "default_released")]
    pub released: bool,
}

const fn default_released() -> bool {
    true
}

impl ChapterSimpleDto {
    #[must_use]
    pub(crate) fn to_s_chapter(&self) -> SChapter {
        let name = if self.released {
            self.name.clone()
        } else {
            format!("🔒 {}", self.name)
        };
        SChapter {
            url: format!("/capitulo/{}", self.id),
            name,
            chapter_number: self.number.unwrap_or(0.0),
            scanlator: None,
            date_upload: parse_iso_instant(self.created_at.as_deref()),
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    #[serde(rename = "obr_id")]
    pub id: i64,
    #[serde(rename = "obr_nome")]
    pub name: String,
    #[serde(rename = "obr_descricao", default)]
    pub description: Option<String>,
    #[serde(rename = "obr_imagem", default)]
    pub image: Option<String>,
    #[serde(default)]
    pub genero: Option<GenreTagDto>,
    #[serde(default)]
    pub tags: Vec<TagDto>,
    #[serde(default)]
    pub status: Option<StatusDto>,
    #[serde(rename = "scan_id", default)]
    pub scan_id: i64,
    #[serde(rename = "capitulos", default)]
    pub chapters: Vec<ChapterSimpleDto>,
}

impl MangaDto {
    #[must_use]
    pub(crate) fn to_s_manga(&self, cdn_api_url: &str, is_details: bool) -> SManga {
        let path = format!("/scans/{}/obras/{}/", self.scan_id, self.id);
        let thumbnail_url = build_image_url(
            &path,
            self.image.as_deref().unwrap_or(""),
            Some(300),
            cdn_api_url,
            false,
        );
        let genre = self
            .genero
            .iter()
            .map(|g| g.name.as_str())
            .chain(self.tags.iter().map(|t| t.name.as_str()))
            .filter(|name| !name.trim().is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let description = self.description.as_deref().map(jsoup_fragment_text);
        let status = self
            .status
            .as_ref()
            .map_or(0, |s| match s.name.to_lowercase().as_str() {
                "em andamento" | "ativo" => 1,
                "concluído" => 2,
                "hiato" => 6,
                "cancelado" => 5,
                _ => 0,
            });
        SManga {
            url: format!("/obra/{}", self.id),
            title: Some(self.name.clone()),
            thumbnail_url: Some(thumbnail_url),
            artist: None,
            author: None,
            description,
            genre: Some(genre),
            status,
            initialized: is_details,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawPageSrc {
    Str(String),
    Obj(PageSrcObj),
}

#[derive(Deserialize)]
struct PageSrcObj {
    src: String,
    #[serde(rename = "is_wp", default)]
    is_wp: bool,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDetailDto {
    #[serde(rename = "cap_numero", default)]
    pub number: Option<f32>,
    #[serde(rename = "cap_paginas", default)]
    pages: Vec<RawPageSrc>,
    #[serde(rename = "obra", default)]
    pub manga: Option<MangaDto>,
}

impl ChapterDetailDto {
    #[must_use]
    pub(crate) fn to_page_list(&self, cdn_url: &str) -> Vec<Page> {
        let obra_id = self.manga.as_ref().map_or(0, |m| m.id);
        let scan_id = self.manga.as_ref().map_or(0, |m| m.scan_id);
        let chapter_number = format_chapter_number(self.number);
        let path = format!("/scans/{scan_id}/obras/{obra_id}/capitulos/{chapter_number}/");
        self.pages
            .iter()
            .enumerate()
            .map(|(idx, raw)| {
                let (src, is_wp) = match raw {
                    RawPageSrc::Str(s) => (s.as_str(), false),
                    RawPageSrc::Obj(obj) => (obj.src.as_str(), obj.is_wp),
                };
                let image_url = build_image_url(&path, src, None, cdn_url, is_wp);
                Page {
                    index: i32::try_from(idx).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                }
            })
            .collect()
    }
}

#[derive(Deserialize)]
pub(crate) struct ErrorDto {
    pub message: String,
}

#[derive(Deserialize)]
pub(crate) struct FiltersDto {
    #[serde(default)]
    generos: Vec<GenreFilterDto>,
    #[serde(default)]
    tags: Vec<TagFilterDto>,
}

impl FiltersDto {
    #[must_use]
    pub(crate) fn genres_list(&self) -> Vec<(String, String)> {
        self.generos
            .iter()
            .map(|g| (g.name.clone(), g.id.to_string()))
            .collect()
    }

    #[must_use]
    pub(crate) fn tags_list(&self) -> Vec<(String, String)> {
        self.tags
            .iter()
            .map(|t| (t.name.clone(), t.id.to_string()))
            .collect()
    }
}

#[derive(Deserialize)]
struct GenreFilterDto {
    #[serde(rename = "gen_nome")]
    name: String,
    #[serde(default, alias = "gen_id")]
    id: i64,
}

#[derive(Deserialize)]
struct TagFilterDto {
    #[serde(rename = "tag_nome")]
    name: String,
    #[serde(default, alias = "tag_id")]
    id: i64,
}

#[must_use]
pub(crate) fn parse_iso_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map_or(0, |dt| dt.timestamp_millis())
}

#[must_use]
pub(crate) fn format_chapter_number(number: Option<f32>) -> String {
    number.map_or_else(
        || "0".to_owned(),
        |n| {
            let s = n.to_string();
            s.strip_suffix(".0").unwrap_or(&s).replace('.', "_")
        },
    )
}

fn is_md5_path(src: &str) -> bool {
    let bytes = src.as_bytes();
    bytes.first() == Some(&b'/')
        && bytes.get(33) == Some(&b'/')
        && bytes
            .get(1..33)
            .is_some_and(|hash| hash.iter().all(u8::is_ascii_hexdigit))
}

fn is_wp_like_path(src: &str) -> bool {
    src.starts_with("uploads/")
        || src.starts_with("wp-content/")
        || src.starts_with("manga_")
        || src.starts_with("WP-manga")
        || is_md5_path(src)
}

#[must_use]
pub(crate) fn normalize_slashes(url: &str) -> String {
    let bytes = url.as_bytes();
    let mut out = String::with_capacity(url.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes.get(i) == Some(&b'/') {
            let preceded_by_colon = i.checked_sub(1).and_then(|j| bytes.get(j)) == Some(&b':');
            if preceded_by_colon {
                out.push('/');
                i += 1;
            } else {
                while bytes.get(i) == Some(&b'/') {
                    i += 1;
                }
                out.push('/');
            }
        } else {
            let ch = url[i..].chars().next().unwrap_or_default();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

#[must_use]
pub(crate) fn build_image_url(
    path: &str,
    src: &str,
    width: Option<i32>,
    base: &str,
    is_wp: bool,
) -> String {
    if src.trim().is_empty() {
        return String::new();
    }
    if src.starts_with("http") {
        return src.to_owned();
    }
    if is_wp_like_path(src) || is_wp {
        let e = if src.starts_with("WP-manga") {
            format!("wp-content/uploads/{src}")
        } else if src.starts_with("uploads/") {
            format!("wp-content/{src}")
        } else if src.starts_with("manga_") {
            format!("wp-content/uploads/WP-manga/data/{src}")
        } else if src.starts_with("wp-content/") {
            src.to_owned()
        } else {
            format!(
                "wp-content/uploads/WP-manga/data/{}",
                src.trim_start_matches('/')
            )
        };
        return normalize_slashes(&format!("{base}/{e}"));
    }
    let query = width.map_or_else(String::new, |w| format!("?width={w}"));
    normalize_slashes(&format!("{base}/{path}/{src}{query}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_slashes_preserves_scheme_and_collapses_others() {
        assert_eq!(
            normalize_slashes("https://cdn.example.com//scans/1//obras/2//img.jpg"),
            "https://cdn.example.com/scans/1/obras/2/img.jpg"
        );
        assert_eq!(
            normalize_slashes("https:///cdn.example.com/a"),
            "https://cdn.example.com/a"
        );
        assert_eq!(normalize_slashes("http://a//b"), "http://a/b");
    }

    #[test]
    fn build_image_url_handles_full_wp_and_relative_paths() {
        assert_eq!(
            build_image_url("/scans/1/obras/2/", "", Some(300), "https://cdn.x", false),
            ""
        );
        assert_eq!(
            build_image_url(
                "/scans/1/obras/2/",
                "https://api.vegitoons.black/cdn/obra/1/capa",
                Some(300),
                "https://cdn.x",
                false
            ),
            "https://api.vegitoons.black/cdn/obra/1/capa"
        );
        assert_eq!(
            build_image_url(
                "/scans/1/obras/2/",
                "cover.jpg",
                Some(300),
                "https://cdn.x",
                false
            ),
            "https://cdn.x/scans/1/obras/2/cover.jpg?width=300"
        );
        assert_eq!(
            build_image_url("", "uploads/a.jpg", None, "https://cdn.x", false),
            "https://cdn.x/wp-content/uploads/a.jpg"
        );
        assert_eq!(
            build_image_url("", "WP-manga/data/a.jpg", None, "https://cdn.x", false),
            "https://cdn.x/wp-content/uploads/WP-manga/data/a.jpg"
        );
        assert_eq!(
            build_image_url("", "manga_123/a.jpg", None, "https://cdn.x", false),
            "https://cdn.x/wp-content/uploads/WP-manga/data/manga_123/a.jpg"
        );
        assert_eq!(
            build_image_url(
                "",
                "/0123456789abcdef0123456789abcdef/p1.jpg",
                None,
                "https://cdn.x",
                false
            ),
            "https://cdn.x/wp-content/uploads/WP-manga/data/0123456789abcdef0123456789abcdef/p1.jpg"
        );
    }

    #[test]
    fn format_chapter_number_matches_kotlin() {
        assert_eq!(format_chapter_number(None), "0");
        assert_eq!(format_chapter_number(Some(12.0)), "12");
        assert_eq!(format_chapter_number(Some(12.5)), "12_5");
    }

    #[test]
    fn parse_iso_instant_parses_rfc3339_offsets() {
        assert_eq!(
            parse_iso_instant(Some("2026-05-31T23:31:16.704-03:00")),
            1_780_281_076_704
        );
        assert_eq!(parse_iso_instant(None), 0);
        assert_eq!(parse_iso_instant(Some("invalid")), 0);
    }

    #[test]
    fn page_list_deserializes_both_strings_and_objects() {
        let json = r#"{
            "cap_id": 1,
            "cap_nome": "Cap 1",
            "cap_numero": 1.5,
            "cap_paginas": [
                "https://cdn.x/p0.jpg",
                {"src": "p1.jpg", "is_wp": false},
                {"src": "custom/p2.jpg", "is_wp": true}
            ],
            "obra": {"obr_id": 10, "obr_nome": "Test", "scan_id": 2}
        }"#;
        let dto: ChapterDetailDto = serde_json::from_str(json).unwrap();
        let pages = dto.to_page_list("https://cdn.x");
        assert_eq!(pages.len(), 3);
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://cdn.x/p0.jpg")
        );
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://cdn.x/scans/2/obras/10/capitulos/1_5/p1.jpg")
        );
        assert_eq!(
            pages.get(2).unwrap().image_url.as_deref(),
            Some("https://cdn.x/wp-content/uploads/WP-manga/data/custom/p2.jpg")
        );
    }
}
