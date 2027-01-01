use std::sync::LazyLock;

use ext_common::api::{
    MangaStats, MangasPage, ReadingMode, SChapter, SManga, SourceError, UpdateStrategy,
};
use regex::Regex;
use serde::Deserialize;
use serde_json::Map;

pub(crate) const DEFAULT_PAGE_SIZE: i32 = 20;

#[derive(Deserialize)]
pub(crate) struct ResponseDto<T> {
    #[serde(default)]
    pub errmsg: String,
    pub data: T,
}

#[derive(Deserialize)]
pub(crate) struct Wrapped<T> {
    #[serde(alias = "comicInfo")]
    pub data: Option<T>,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    id: i32,
    title: String,
    #[serde(rename = "aliasName", default)]
    alias_name: Option<String>,
    #[serde(rename = "realName", default)]
    real_name: Option<String>,
    #[serde(default)]
    cover: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    types: Option<Vec<TagDto>>,
    #[serde(default)]
    status: Option<Vec<TagDto>>,
    #[serde(default)]
    authors: Option<Vec<TagDto>>,
    #[serde(rename = "islong", default)]
    is_long: Option<i32>,
    #[serde(rename = "hit_num", default)]
    hit_num: Option<i64>,
    #[serde(rename = "subscribe_num", default)]
    subscribe_num: Option<i64>,
}

impl MangaDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let mut alt_titles = Vec::new();
        let candidates = self.real_name.iter().map(String::as_str).chain(
            self.alias_name
                .as_deref()
                .into_iter()
                .flat_map(|s| s.split([',', '，'])),
        );
        for candidate in candidates {
            let trimmed = candidate.trim();
            if !trimmed.is_empty() && !alt_titles.iter().any(|existing| existing == trimmed) {
                alt_titles.push(trimmed.to_owned());
            }
        }
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            alt_titles,
            thumbnail_url: self.cover.clone(),
            artist: None,
            author: join_tags(self.authors.as_deref()),
            description: self.description.clone(),
            genre: join_tags(self.types.as_deref()),
            status: parse_status(
                self.status
                    .as_ref()
                    .and_then(|status| status.first())
                    .map_or("", |tag| tag.name.as_str()),
            ),
            stats: MangaStats {
                views: self.hit_num,
                likes: None,
                followers: self.subscribe_num,
            },
            reading_mode: (self.is_long == Some(1)).then_some(ReadingMode::LongStrip),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDataDto {
    id: i32,
    #[serde(alias = "last_update_chapter_id")]
    last_update_chapter_id: i32,
    #[serde(alias = "last_updatetime")]
    last_update_time: i64,
    #[serde(alias = "chapters", default)]
    pub chapter_list: Option<Vec<ChapterGroupDto>>,
    #[serde(rename = "isHideChapter", default)]
    is_hide_chapter: Option<i32>,
    #[serde(rename = "canRead", default)]
    can_read: Option<bool>,
}

impl ChapterDataDto {
    #[must_use]
    pub(crate) fn should_refetch(&self) -> bool {
        self.is_hide_chapter == Some(1) && self.can_read == Some(true)
    }

    pub(crate) fn parse_chapter_list(&self, now: i64) -> Result<Vec<SChapter>, SourceError> {
        let groups = self.chapter_list.as_ref().ok_or_else(empty_chapters)?;
        let manga_id = self.id.to_string();
        let last_update_chapter = self.last_update_chapter_id.to_string();
        let mut chapters = Vec::new();
        for group in groups {
            for chapter in &group.data {
                let mut parsed = chapter.to_schapter();
                parsed.scanlator = Some(group.title.clone());
                if now - parsed.date_upload < 10_000 {
                    parsed.date_upload = if parsed.url == last_update_chapter {
                        self.last_update_time.saturating_mul(1000)
                    } else {
                        0
                    };
                }
                parsed.url = format!("{manga_id}/{}", parsed.url);
                chapters.push(parsed);
            }
        }
        if chapters.is_empty() {
            return Err(empty_chapters());
        }
        Ok(chapters)
    }
}

fn empty_chapters() -> SourceError {
    SourceError::Other("章节列表为空，用户权限不足或漫画不存在".to_owned())
}

#[derive(Deserialize)]
pub(crate) struct ChapterGroupDto {
    title: String,
    data: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    #[serde(rename = "chapter_id")]
    id: i32,
    #[serde(rename = "chapter_title")]
    chapter_title: String,
    #[serde(rename = "chapter_name", default)]
    chapter_name: Option<String>,
    #[serde(default)]
    updatetime: Option<i64>,
}

impl ChapterDto {
    #[must_use]
    pub(crate) fn to_schapter(&self) -> SChapter {
        let raw = self
            .chapter_name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or(&self.chapter_title)
            .trim();
        SChapter {
            url: self.id.to_string(),
            name: format_chapter_name(raw),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: self.updatetime.map_or(0, |time| time.saturating_mul(1000)),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterImagesDto {
    #[serde(rename = "page_url_hd")]
    pub images: Vec<String>,
    #[serde(rename = "canRead")]
    pub can_read: bool,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    #[serde(alias = "comicList", default)]
    list: Option<Vec<PageItemDto>>,
    #[serde(default)]
    page: Option<i32>,
    #[serde(default)]
    size: Option<i32>,
    #[serde(alias = "totalNum")]
    total: i32,
}

impl PageDto {
    pub(crate) fn to_mangas_page(&self, page: i32) -> Result<MangasPage, SourceError> {
        let current_page = self.page.unwrap_or(page);
        let page_size = self.size.unwrap_or(DEFAULT_PAGE_SIZE);
        let list = self
            .list
            .as_ref()
            .filter(|list| !list.is_empty())
            .ok_or_else(|| SourceError::Other("漫画结果为空，请检查输入".to_owned()))?;
        Ok(MangasPage {
            mangas: list.iter().map(PageItemDto::to_smanga).collect(),
            has_next_page: current_page.saturating_mul(page_size) < self.total,
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct PageItemDto {
    #[serde(default)]
    id: Option<i32>,
    #[serde(rename = "comic_id", default)]
    comic_id: Option<i32>,
    #[serde(alias = "name")]
    title: String,
    #[serde(default)]
    authors: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    cover: Option<String>,
    #[serde(default)]
    types: Option<String>,
}

impl PageItemDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        let id = self
            .comic_id
            .filter(|id| *id != 0)
            .or(self.id)
            .unwrap_or_default();
        SManga {
            url: id.to_string(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover.clone(),
            artist: None,
            author: self.authors.as_deref().map(format_list),
            description: None,
            genre: self.types.as_deref().map(format_list),
            status: parse_status(self.status.as_deref().unwrap_or("")),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct TagDto {
    #[serde(rename = "tag_name")]
    pub name: String,
}

fn join_tags(tags: Option<&[TagDto]>) -> Option<String> {
    tags.map(|tags| {
        tags.iter()
            .map(|tag| tag.name.clone())
            .collect::<Vec<_>>()
            .join(", ")
    })
}

pub(crate) fn parse_status(status: &str) -> i32 {
    match status {
        "连载中" => 1,
        "已完结" => 2,
        _ => 0,
    }
}

pub(crate) fn format_list(value: &str) -> String {
    value.replace('/', ", ")
}

static CHAPTER_NAME_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:连载版?)?(\d[.\d]*)([话卷])?$").ok());

pub(crate) fn format_chapter_name(name: &str) -> String {
    let Some(re) = CHAPTER_NAME_RE.as_ref() else {
        return name.to_owned();
    };
    let Some(captures) = re.captures(name) else {
        return name.to_owned();
    };
    let number = captures.get(1).map_or("", |m| m.as_str());
    let kind = captures.get(2).map_or("话", |m| m.as_str());
    format!("第{number}{kind}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_names_are_normalized() {
        assert_eq!(format_chapter_name("2话"), "第2话");
        assert_eq!(format_chapter_name("1卷"), "第1卷");
        assert_eq!(format_chapter_name("连载2话"), "第2话");
        assert_eq!(format_chapter_name("第02话 起床"), "第02话 起床");
        assert_eq!(format_chapter_name("12.5话"), "第12.5话");
    }

    #[test]
    fn list_values_use_commas() {
        assert_eq!(format_list("魔法/奇幻/ゆり"), "魔法, 奇幻, ゆり");
        assert_eq!(format_list("爱情"), "爱情");
    }

    #[test]
    fn page_items_pick_the_right_id() {
        let item: PageItemDto = serde_json::from_str(
            r#"{"id": 38468, "comic_id": 0, "title": "T", "authors": "a/b", "status": "连载中", "cover": "c", "types": "x/y"}"#,
        )
        .expect("item");
        let manga = item.to_smanga();
        assert_eq!(manga.url, "38468");
        assert_eq!(manga.author.as_deref(), Some("a, b"));
        assert_eq!(manga.genre.as_deref(), Some("x, y"));
        assert_eq!(manga.status, 1);
    }

    #[test]
    fn chapter_groups_apply_the_latest_update_time() {
        let dto: ChapterDataDto = serde_json::from_str(
            r#"{"id": 89733, "last_update_chapter_id": 195734, "last_updatetime": 1796484973,
                "chapters": [{"title": "连载", "data": [
                    {"chapter_id": 195734, "chapter_title": "2话", "updatetime": 1796484973},
                    {"chapter_id": 195733, "chapter_title": "1话", "updatetime": 1796484862}
                ]}], "canRead": true}"#,
        )
        .expect("dto");
        let chapters = dto.parse_chapter_list(1_796_484_973_000).expect("chapters");
        assert_eq!(chapters.first().unwrap().url, "89733/195734");
        assert_eq!(chapters.first().unwrap().name, "第2话");
        assert_eq!(chapters.first().unwrap().scanlator.as_deref(), Some("连载"));
        assert_eq!(chapters.first().unwrap().date_upload, 1_796_484_973_000);
        assert_eq!(chapters.get(1).unwrap().date_upload, 1_796_484_862_000);
    }
}
