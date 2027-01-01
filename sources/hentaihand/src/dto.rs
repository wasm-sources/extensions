use chrono::{Duration, NaiveDate, TimeZone, Utc};
use ext_common::api::{ExtraInfo, Page, SChapter, SManga, UpdateStrategy};
use serde::{Deserialize, Serialize};
use serde_json::Map;

#[derive(Deserialize)]
pub(crate) struct ResponseDto<T> {
    pub data: T,
    pub next_page_url: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct LoginRequestDto<'a> {
    pub username: &'a str,
    pub password: &'a str,
    pub remember_me: bool,
}

#[derive(Deserialize)]
pub(crate) struct LoginResponseDto {
    pub auth: AuthDto,
}

#[derive(Deserialize)]
pub(crate) struct AuthDto {
    pub access_token: String,
}

#[derive(Deserialize)]
pub(crate) struct PageListResponseDto {
    pub images: Vec<PageDto>,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    pub page: i32,
    pub source_url: String,
}

impl PageListResponseDto {
    pub(crate) fn into_page_list(self) -> Vec<Page> {
        self.images
            .into_iter()
            .map(|p| Page {
                index: p.page,
                url: String::new(),
                image_url: Some(p.source_url),
                music_key: None,
            })
            .collect()
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub slug: String,
    pub name: Option<String>,
    pub added_at: Option<String>,
    pub updated_at: Option<String>,
}

impl ChapterDto {
    pub(crate) fn to_schapter_with_slug(&self, manga_slug: &str, now_ms: i64) -> SChapter {
        SChapter {
            url: format!("{manga_slug}/{}", self.slug),
            name: self.name.clone().unwrap_or_else(|| "Chapter".to_owned()),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_date(self.added_at.as_deref(), now_ms),
            memo: Map::new(),
            ..Default::default()
        }
    }

    pub(crate) fn to_single_schapter(&self, now_ms: i64) -> SChapter {
        SChapter {
            url: self.slug.clone(),
            name: "Chapter".to_owned(),
            chapter_number: 1.0,
            scanlator: None,
            date_upload: parse_date(self.updated_at.as_deref(), now_ms),
            memo: Map::new(),
            number: Some("1".to_owned()),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    pub slug: String,
    pub title: String,
    pub image_url: Option<String>,
    pub artists: Option<Vec<NameDto>>,
    pub authors: Option<Vec<NameDto>>,
    pub tags: Option<Vec<NameDto>>,
    pub relationships: Option<Vec<NameDto>>,
    pub status: Option<String>,
    pub alternative_title: Option<String>,
    pub groups: Option<Vec<NameDto>>,
    pub description: Option<String>,
    pub pages: Option<i32>,
    pub category: Option<NameDto>,
    pub language: Option<NameDto>,
    pub parodies: Option<Vec<NameDto>>,
    pub characters: Option<Vec<NameDto>>,
}

#[derive(Deserialize)]
pub(crate) struct NameDto {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct IdDto {
    pub id: i32,
    pub name: String,
}

fn join_names(items: Option<&[NameDto]>) -> Option<String> {
    let slice = items?;
    if slice.is_empty() {
        return None;
    }
    Some(
        slice
            .iter()
            .map(|n| n.name.as_str())
            .collect::<Vec<_>>()
            .join(", "),
    )
}

impl MangaDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/en/comic/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: self.image_url.clone(),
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

    pub(crate) fn to_smanga_details(&self, lang: &str) -> SManga {
        let mut manga = self.to_smanga();
        manga.initialized = true;
        manga.artist = join_names(self.artists.as_deref());
        manga.author = join_names(self.authors.as_deref()).or_else(|| manga.artist.clone());

        let mut all_genres = Vec::new();
        if let Some(tags) = &self.tags {
            all_genres.extend(tags.iter().map(|n| n.name.as_str()));
        }
        if let Some(rels) = &self.relationships {
            all_genres.extend(rels.iter().map(|n| n.name.as_str()));
        }
        manga.genre = if all_genres.is_empty() {
            None
        } else {
            Some(all_genres.join(", "))
        };

        manga.status = match self.status.as_deref() {
            Some("ongoing" | "onhold") => 1,
            _ => 2,
        };

        let pages_str = self.pages.map(|p| p.to_string());
        let groups_str = join_names(self.groups.as_deref());
        let parodies_str = join_names(self.parodies.as_deref());
        let characters_str = join_names(self.characters.as_deref());

        if let Some(alt) = self
            .alternative_title
            .as_deref()
            .map(str::trim)
            .filter(|a| !a.is_empty() && !a.eq_ignore_ascii_case(self.title.trim()))
        {
            manga.alt_titles = vec![alt.to_owned()];
        }
        let parts: Vec<String> = [
            ("Alternative Title", self.alternative_title.as_deref()),
            ("Groups", groups_str.as_deref()),
            ("Description", self.description.as_deref()),
            ("Pages", pages_str.as_deref()),
            ("Category", self.category.as_ref().map(|c| c.name.as_str())),
            ("Language", self.language.as_ref().map(|l| l.name.as_str())),
            ("Parodies", parodies_str.as_deref()),
            ("Characters", characters_str.as_deref()),
        ]
        .into_iter()
        .filter_map(|(label, val)| {
            let v = val?;
            if v.is_empty() {
                None
            } else {
                Some(format!("{label}: {v}"))
            }
        })
        .collect();
        manga.description = Some(parts.join("\n\n"));
        for (label, val) in [
            ("Groups", groups_str.as_deref()),
            ("Pages", pages_str.as_deref()),
            ("Parodies", parodies_str.as_deref()),
            ("Characters", characters_str.as_deref()),
        ] {
            if let Some(v) = val.map(str::trim).filter(|v| !v.is_empty()) {
                manga.extra_info.push(ExtraInfo {
                    label: label.to_owned(),
                    value: v.to_owned(),
                });
            }
        }
        if lang == "all" {
            manga.language = self
                .language
                .as_ref()
                .and_then(|l| language_tag(&l.name))
                .map(str::to_owned);
        }
        manga
    }
}

fn parse_date(date: Option<&str>, now_ms: i64) -> i64 {
    let Some(date) = date else {
        return 0;
    };
    if date.contains("day") {
        let digits: String = date.chars().filter(char::is_ascii_digit).collect();
        if let Ok(days) = digits.parse::<i64>()
            && let Some(dt) = Utc.timestamp_millis_opt(now_ms).single()
        {
            return (dt - Duration::days(days)).timestamp_millis();
        }
        return 0;
    }
    NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map_or(0, |dt| dt.and_utc().timestamp_millis())
}

fn language_tag(english_name: &str) -> Option<&'static str> {
    match english_name.trim().to_lowercase().as_str() {
        "english" => Some("en"),
        "japanese" => Some("ja"),
        "chinese" => Some("zh"),
        "korean" => Some("ko"),
        "spanish" => Some("es"),
        "french" => Some("fr"),
        "german" => Some("de"),
        "italian" => Some("it"),
        "portuguese" => Some("pt"),
        "russian" => Some("ru"),
        "vietnamese" => Some("vi"),
        "thai" => Some("th"),
        "indonesian" => Some("id"),
        "polish" => Some("pl"),
        "dutch" => Some("nl"),
        "turkish" => Some("tr"),
        "arabic" => Some("ar"),
        "ukrainian" => Some("uk"),
        "czech" => Some("cs"),
        "hungarian" => Some("hu"),
        "romanian" => Some("ro"),
        "swedish" => Some("sv"),
        "finnish" => Some("fi"),
        "danish" => Some("da"),
        "norwegian" => Some("no"),
        "greek" => Some("el"),
        "hebrew" => Some("he"),
        "hindi" => Some("hi"),
        "tagalog" => Some("tl"),
        "malay" => Some("ms"),
        "catalan" => Some("ca"),
        "esperanto" => Some("eo"),
        "latin" => Some("la"),
        _ => None,
    }
}
