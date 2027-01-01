use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::LazyLock;

use chrono::{Datelike, Months, TimeZone, Utc};
use ext_common::api::{ContentRating, MangaTracker, SChapter, SManga, UpdateStrategy};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value};
use url::Url;

use crate::markdown::MarkdownDescription;

pub(crate) const CHAPTER_ID_MEMO: &str = "chapterId";
pub(crate) const CHAPTER_VOTES_MEMO: &str = "votes";
pub(crate) const CHAPTER_OFFICIAL_MEMO: &str = "official";
pub(crate) const CHAPTER_GROUP_ID_MEMO: &str = "groupId";
pub(crate) const CHAPTER_LIST_DEDUPLICATED_MEMO: &str = "chapterListDeduplicated";
pub(crate) const CHAPTER_LIST_BLOCKED_GROUPS_MEMO: &str = "chapterListBlacklist";
pub(crate) const CHAPTER_DATA_VERSION_MEMO: &str = "chapterDataVersion";

static DATE_REGEX: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"^(\d+)\s*(s|m|h|d|w|mo|mos|y|yr|yrs|min|mins|sec|secs|hr|hrs|day|days|week|weeks|month|months|year|years)$").ok()
});

#[derive(Deserialize)]
pub(crate) struct Term {
    pub title: String,
}

#[derive(Deserialize)]
pub(crate) struct TagSearchResponse {
    pub result: Vec<TagSearchHit>,
}

#[derive(Deserialize)]
pub(crate) struct TagSearchHit {
    pub id: i64,
    pub label: String,
}

#[derive(Deserialize)]
pub(crate) struct Poster {
    #[serde(default)]
    medium: Option<String>,
    #[serde(default)]
    large: Option<String>,
}

impl Poster {
    fn resolve(&self, base_url: &Url) -> Option<String> {
        let path = self.large.as_deref().or(self.medium.as_deref())?;
        base_url.join(path).ok().map(|u| u.to_string())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Manga {
    title: String,
    #[serde(default)]
    alt_titles: Vec<String>,
    #[serde(default)]
    synopsis: Option<String>,
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    poster: Option<Poster>,
    #[serde(default)]
    status: String,
    #[serde(default = "default_content_rating")]
    content_rating: String,
    #[serde(default)]
    authors: Option<Vec<Term>>,
    #[serde(default)]
    artists: Option<Vec<Term>>,
    #[serde(default)]
    genres: Option<Vec<Term>>,
    #[serde(default)]
    tags: Option<Vec<Term>>,
    #[serde(default)]
    demographics: Option<Vec<Term>>,
    #[serde(default)]
    formats: Option<Vec<Term>>,
    #[serde(default)]
    publishers: Option<Vec<Term>>,
    #[serde(default)]
    rated_avg: f64,
    #[serde(default)]
    rated_count: i64,
    #[serde(default)]
    follows_total: i64,
    #[serde(default)]
    rank: i32,
    #[serde(default)]
    year: Option<i32>,
    #[serde(default)]
    original_language: Option<String>,
    #[serde(default)]
    links: Option<HashMap<String, Option<String>>>,
    url: String,
}

fn default_content_rating() -> String {
    "safe".to_owned()
}

impl Manga {
    pub(crate) fn to_smanga(&self, base_url: &Url) -> SManga {
        let genres = self.genre_names();
        let mut desc = MarkdownDescription::default();
        desc.rating((self.rated_avg > 0.0).then_some(self.rated_avg));
        desc.markdown(self.synopsis.as_deref());
        desc.alt_titles(&self.alt_titles);
        let year_str = self.year.filter(|&y| y > 0).map(|y| y.to_string());
        desc.field("Year", year_str.as_deref());
        let lang_str = self.original_language.as_deref().map(str::to_uppercase);
        desc.field("Language", lang_str.as_deref());
        let pub_str = self
            .publishers
            .as_deref()
            .map(join_terms)
            .filter(|s| !s.is_empty());
        desc.field("Publisher", pub_str.as_deref());
        let rating_label = capitalize_first(&self.content_rating);
        desc.field("Content rating", Some(&rating_label));
        let rank_str = (self.rank > 0).then(|| format!("#{}", self.rank));
        desc.field("Rank", rank_str.as_deref());
        let rated_str = (self.rated_count > 0).then(|| self.rated_count.to_string());
        desc.field("Rated by", rated_str.as_deref());
        let follows_str = (self.follows_total > 0).then(|| self.follows_total.to_string());
        desc.field("Followed by", follows_str.as_deref());
        desc.links(&self.tracker_links(), "Trackers");

        SManga {
            url: after_title(&self.url),
            title: Some(self.title.clone()),
            artist: self.artists.as_deref().map(join_terms),
            author: self.authors.as_deref().map(join_terms),
            description: desc.build(),
            genre: Some(genres.join(", ")),
            genres,
            alt_titles: self.alt_titles.clone(),
            original_language: self.original_language.clone().filter(|s| !s.is_empty()),
            rating: (self.rated_avg > 0.0)
                .then_some(self.rated_avg)
                .and_then(|score| {
                    ext_common::metadata::rating_from_scale(
                        score,
                        10.0,
                        i32::try_from(self.rated_count).ok().filter(|v| *v > 0),
                    )
                }),
            stats: ext_common::api::MangaStats {
                followers: (self.follows_total > 0).then_some(self.follows_total),
                ..Default::default()
            },
            extra_info: [
                ("Year", year_str),
                ("Publisher", pub_str),
                ("Content rating", Some(rating_label)),
                ("Rank", rank_str),
            ]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|s| !s.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.to_owned(),
                        value,
                    })
            })
            .collect(),
            external_links: self
                .tracker_links()
                .into_iter()
                .filter_map(|(label, url)| {
                    url.map(|url| ext_common::api::ExternalLink {
                        label,
                        url,
                        language: None,
                    })
                })
                .collect(),

            status: self.parse_status(),
            thumbnail_url: self.poster.as_ref().and_then(|p| p.resolve(base_url)),
            content_rating: self.parse_content_rating(),
            trackers: self.parse_trackers(),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }

    pub(crate) fn to_basic_smanga(&self, base_url: &Url) -> SManga {
        SManga {
            url: after_title(&self.url),
            title: Some(self.title.clone()),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: self.parse_status(),
            thumbnail_url: self.poster.as_ref().and_then(|p| p.resolve(base_url)),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn parse_status(&self) -> i32 {
        match self.status.as_str() {
            "releasing" => 1,
            "finished" => 2,
            "cancelled" | "discontinued" => 5,
            "on_hiatus" => 6,
            _ => 0,
        }
    }

    fn parse_content_rating(&self) -> Option<ContentRating> {
        match self.content_rating.as_str() {
            "safe" => Some(ContentRating::Everyone),
            "suggestive" => Some(ContentRating::Teen),
            "erotica" => Some(ContentRating::Mature),
            "pornographic" => Some(ContentRating::Adults),
            _ => None,
        }
    }

    fn tracker_id(&self, site: &str) -> Option<String> {
        let raw = self.links.as_ref()?.get(site)?.as_deref()?;
        let url = Url::parse(raw).ok()?;
        url.path_segments()?.next_back().map(str::to_owned)
    }

    fn parse_trackers(&self) -> BTreeMap<MangaTracker, String> {
        let mut out = BTreeMap::new();
        if let Some(id) = self.tracker_id("al") {
            out.insert(MangaTracker::AniList, id);
        }
        if let Some(id) = self.tracker_id("mb") {
            out.insert(MangaTracker::MangaBaka, id);
        }
        if let Some(id) = self
            .tracker_id("mu")
            .and_then(|raw| i64::from_str_radix(&raw, 36).ok())
            .map(|num| num.to_string())
        {
            out.insert(MangaTracker::MangaUpdates, id);
        }
        if let Some(id) = self.tracker_id("mal") {
            out.insert(MangaTracker::MyAnimeList, id);
        }
        out
    }

    fn tracker_links(&self) -> Vec<(String, Option<String>)> {
        let Some(link_map) = &self.links else {
            return Vec::new();
        };
        let known_sites = [
            ("al", "AniList"),
            ("mal", "MyAnimeList"),
            ("mu", "MangaUpdates"),
            ("md", "MangaDex"),
            ("mb", "MangaBaka"),
        ];
        let mut out: Vec<(String, Option<String>)> = known_sites
            .iter()
            .map(|(key, name)| {
                let val = link_map.get(*key).and_then(Clone::clone);
                ((*name).to_owned(), val)
            })
            .collect();
        let known_keys: HashSet<&str> = known_sites.iter().map(|(k, _)| *k).collect();
        for (key, url) in link_map {
            if !known_keys.contains(key.as_str()) {
                let filtered = url.as_ref().filter(|u| u.starts_with("http")).cloned();
                out.push((key.to_uppercase(), filtered));
            }
        }
        out
    }

    fn genre_names(&self) -> Vec<String> {
        let mut items: Vec<String> = Vec::new();
        let type_label = match self.kind.as_str() {
            "manhwa" => "Manhwa",
            "manhua" => "Manhua",
            "manga" => "Manga",
            _ => "Other",
        };
        items.push(type_label.to_owned());
        for terms in [&self.formats, &self.genres, &self.demographics, &self.tags]
            .into_iter()
            .flatten()
        {
            items.extend(terms.iter().map(|t| t.title.clone()));
        }
        if self.content_rating == "erotica" || self.content_rating == "pornographic" {
            items.push("NSFW".to_owned());
        }
        let mut seen = HashSet::new();
        items.retain(|item| seen.insert(item.clone()));
        items
    }
}

fn after_title(url: &str) -> String {
    url.split_once("/title")
        .map_or_else(|| url.to_owned(), |(_, rest)| rest.to_owned())
}

fn join_terms(terms: &[Term]) -> String {
    terms
        .iter()
        .map(|t| t.title.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

#[derive(Deserialize)]
pub(crate) struct ApiResponse<T> {
    pub result: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Meta {
    pub page: i32,
    pub last_page: i32,
}

#[derive(Deserialize)]
pub(crate) struct MangaItems {
    pub items: Vec<Manga>,
    pub meta: Meta,
}

#[derive(Deserialize)]
pub(crate) struct ChapterItems {
    pub items: Vec<Chapter>,
    pub meta: Meta,
}

#[derive(Deserialize)]
pub(crate) struct ApiRefusal {
    #[serde(default)]
    pub code: Option<Value>,
    #[serde(default)]
    pub error: Option<String>,
}

impl ApiRefusal {
    #[must_use]
    pub(crate) fn code_str(&self) -> Option<String> {
        match self.code.as_ref()? {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct EncryptedBody {
    pub e: String,
}

#[derive(Deserialize)]
pub(crate) struct Uploader {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chapter {
    pub id: i64,
    url: String,
    number: f64,
    #[serde(default)]
    volume: i32,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    votes: i64,
    #[serde(default)]
    created_at_formatted: String,
    #[serde(default)]
    group: Option<Uploader>,
    #[serde(default)]
    creator: Option<Uploader>,
    #[serde(default)]
    is_official: bool,
}

impl Chapter {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.chapter_number is f32 matching Tachiyomi"
    )]
    pub(crate) fn to_schapter(&self, now_ms: i64) -> SChapter {
        let mut memo = Map::new();
        memo.insert(CHAPTER_ID_MEMO.to_owned(), Value::from(self.id));
        memo.insert(CHAPTER_VOTES_MEMO.to_owned(), Value::from(self.votes));
        memo.insert(
            CHAPTER_OFFICIAL_MEMO.to_owned(),
            Value::from(self.is_official),
        );
        if let Some(group_id) = self.group.as_ref().and_then(|g| g.id) {
            memo.insert(CHAPTER_GROUP_ID_MEMO.to_owned(), Value::from(group_id));
        }

        let mut name = String::new();
        if self.volume > 0 {
            let _formatted = write!(name, "Vol. {} ", self.volume);
        }
        name.push_str("Chapter ");
        let num_str = format_chapter_number(self.number);
        name.push_str(&num_str);
        if let Some(ch_name) = self.name.as_deref().filter(|s| !s.is_empty()) {
            name.push_str(": ");
            name.push_str(ch_name);
        }

        let scanlator = self
            .group
            .as_ref()
            .and_then(|g| g.name.clone())
            .or_else(|| self.creator.as_ref().and_then(|c| c.name.clone()))
            .unwrap_or_else(|| {
                if self.is_official {
                    "Official".to_owned()
                } else {
                    "Unknown".to_owned()
                }
            });

        SChapter {
            url: self.url.strip_prefix('/').unwrap_or(&self.url).to_owned(),
            name,
            date_upload: parse_relative_date(&self.created_at_formatted, now_ms),
            number: Some(ext_common::metadata::chapter_number_string(self.number)),
            volume: (self.volume > 0).then(|| self.volume.to_string()),
            scanlators: vec![scanlator.clone()],
            chapter_number: self.number as f32,
            scanlator: Some(scanlator),
            memo,
            ..Default::default()
        }
    }
}

fn format_chapter_number(number: f64) -> String {
    let s = number.to_string();
    s.strip_suffix(".0").unwrap_or(&s).to_owned()
}

#[derive(Deserialize)]
pub(crate) struct ChapterPagesResult {
    pub pages: ChapterPages,
}

#[derive(Deserialize)]
pub(crate) struct ChapterPages {
    pub items: Vec<PageDto>,
    #[serde(default)]
    alt: Vec<String>,
    #[serde(default)]
    alt2: Option<Value>,
    #[serde(default, rename = "alt_node")]
    alt_node: Option<Value>,
}

impl ChapterPages {
    #[must_use]
    pub(crate) fn alt_hosts(&self, host: &str, index: usize) -> Vec<String> {
        let (label, domain) = host.split_once('.').unwrap_or((host, ""));
        let mut domains: Vec<String> = Vec::new();
        push_unique(&mut domains, domain.to_owned());
        if let Some(alt) = index
            .checked_rem(self.alt.len())
            .and_then(|i| self.alt.get(i))
        {
            push_unique(&mut domains, alt.clone());
        }
        if let Some(alt2) = json_primitive_content(self.alt2.as_ref()) {
            push_unique(&mut domains, alt2);
        }
        let mut labels: Vec<String> = Vec::new();
        push_unique(&mut labels, label.to_owned());
        if let Some(alt_node) = json_primitive_content(self.alt_node.as_ref()) {
            push_unique(&mut labels, alt_node);
        }
        let mut out = Vec::new();
        for l in &labels {
            for d in &domains {
                let candidate = format!("{l}.{d}");
                if candidate != host {
                    out.push(candidate);
                }
            }
        }
        out
    }
}

fn push_unique(list: &mut Vec<String>, item: String) {
    if !list.contains(&item) {
        list.push(item);
    }
}

fn json_primitive_content(val: Option<&Value>) -> Option<String> {
    match val? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    pub url: String,
}

pub(crate) fn parse_relative_date(date_str: &str, now_ms: i64) -> i64 {
    if date_str.is_empty() {
        return 0;
    }
    let lowered = date_str.trim().to_lowercase();
    let trimmed = lowered.strip_suffix(" ago").unwrap_or(&lowered);
    let Some(caps) = DATE_REGEX.as_ref().and_then(|re| re.captures(trimmed)) else {
        return 0;
    };
    let Ok(amount) = caps[1].parse::<i64>() else {
        return 0;
    };
    let unit = &caps[2];
    let Some(now) = Utc.timestamp_millis_opt(now_ms).single() else {
        return 0;
    };
    let result = match unit {
        "s" | "sec" | "secs" => Some(now - chrono::Duration::seconds(amount)),
        "m" | "min" | "mins" => Some(now - chrono::Duration::minutes(amount)),
        "h" | "hr" | "hrs" => Some(now - chrono::Duration::hours(amount)),
        "d" | "day" | "days" => Some(now - chrono::Duration::days(amount)),
        "w" | "week" | "weeks" => Some(now - chrono::Duration::weeks(amount)),
        "mo" | "mos" | "month" | "months" => u32::try_from(amount)
            .ok()
            .and_then(|m| now.checked_sub_months(Months::new(m))),
        "y" | "yr" | "yrs" | "year" | "years" => i32::try_from(amount)
            .ok()
            .and_then(|y| now.with_year(now.year() - y)),
        _ => Some(now),
    };
    result.map_or(0, |dt| dt.timestamp_millis())
}
