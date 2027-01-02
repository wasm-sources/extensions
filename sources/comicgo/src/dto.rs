use std::collections::BTreeMap;

use chrono::DateTime;
use ext_common::api::{
    ChapterStats, ContentAccess, ContentRating, ExternalLink, ExtraInfo, MangaStats, MangaTracker,
    ReadingMode, SChapter, SManga, STATUS_CANCELLED, STATUS_COMPLETED, STATUS_ON_HIATUS,
    STATUS_ONGOING, STATUS_UNKNOWN, STATUS_UPCOMING,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use serde::Deserialize;
use url::Url;

pub(crate) const COMIC_TYPES: &[(&str, &str)] =
    &[("manga", "มังงะ"), ("manhwa", "มังฮวา"), ("manhua", "มังฮัว")];

pub(crate) const TAXON_KINDS: &[(&str, &str)] = &[
    ("genre", "แนว"),
    ("tag", "แท็ก"),
    ("trope", "พล็อต"),
    ("theme", "ธีม"),
    ("warning", "คำเตือน"),
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchPage {
    pub(crate) hits: Vec<SearchHit>,
    pub(crate) total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct SearchHit {
    pub(crate) comic: Comic,
}

#[derive(Deserialize)]
pub(crate) struct ComicPage {
    pub(crate) comic: Comic,
    pub(crate) chapters: ChapterList,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Comic {
    pub(crate) slug: String,
    title: String,
    #[serde(default)]
    alt_titles: Vec<String>,
    cover: Cover,
    #[serde(rename = "type")]
    kind: String,
    status: String,
    is_nsfw: bool,
    rating_avg: Option<f64>,
    rating_count: i32,
    views_total: i64,
    bookmark_count: i64,
    #[serde(default)]
    genres: Vec<Taxon>,
    taxa: Option<Vec<Taxon>>,
    description: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    release_year: Option<i32>,
    links: Option<BTreeMap<String, String>>,
}

impl Comic {
    pub(crate) fn to_smanga(&self, initialized: bool) -> SManga {
        let taxa = self.taxa.as_deref().unwrap_or(&self.genres);
        let slugs: Vec<&str> = taxa.iter().map(|t| t.slug.as_str()).collect();
        let parsed_links: Vec<Url> = self
            .links
            .iter()
            .flat_map(|map| map.values())
            .filter_map(|raw| Url::parse(raw).ok())
            .collect();

        let title_lower = self.title.trim().to_lowercase();
        let alt_titles: Vec<String> = self
            .alt_titles
            .iter()
            .filter(|alt| alt.trim().to_lowercase() != title_lower)
            .cloned()
            .collect();

        let status = match self.status.as_str() {
            "ongoing" => STATUS_ONGOING,
            "completed" => STATUS_COMPLETED,
            "hiatus" => STATUS_ON_HIATUS,
            "cancelled" => STATUS_CANCELLED,
            "upcoming" => STATUS_UPCOMING,
            _ => STATUS_UNKNOWN,
        };

        let original_language = if slugs.contains(&"thai-comic") {
            Some("th".to_owned())
        } else {
            comic_type_language(&self.kind).map(str::to_owned)
        };

        let content_rating = if self.is_nsfw || slugs.contains(&"adult") {
            Some(ContentRating::Adults)
        } else if slugs.contains(&"mature") {
            Some(ContentRating::Mature)
        } else {
            None
        };

        let rating = self
            .rating_avg
            .and_then(|avg| rating_from_scale(avg, 10.0, Some(self.rating_count)));

        let mut desc_builder = MarkdownDescription::default();
        if let Some(desc) = self.description.as_deref() {
            desc_builder.description_text(desc);
        }

        let type_label = COMIC_TYPES
            .iter()
            .find(|(key, _)| *key == self.kind.as_str())
            .map_or(self.kind.as_str(), |(_, label)| *label);
        let mut genres = Vec::with_capacity(1 + taxa.len());
        genres.push(type_label.to_owned());
        genres.extend(taxa.iter().map(|t| t.name.clone()));

        let external_links = collect_external_links(&parsed_links);
        let extra_info = self
            .release_year
            .map(|year| ExtraInfo {
                label: "ปีที่เผยแพร่".to_owned(),
                value: year.to_string(),
            })
            .into_iter()
            .collect();
        let trackers = collect_trackers(&parsed_links);
        let manga_stats = MangaStats {
            views: Some(self.views_total),
            followers: Some(self.bookmark_count),
            ..Default::default()
        };

        let reading_mode = slugs.contains(&"webtoon").then_some(ReadingMode::LongStrip);

        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.cover.large.clone()),
            artist: self.artist.clone(),
            author: self.author.clone(),
            description: desc_builder.build(),
            status,
            initialized,
            alt_titles,
            original_language,
            content_rating,
            rating,
            genres,
            external_links,
            extra_info,
            trackers,
            stats: manga_stats,
            reading_mode,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Cover {
    #[serde(rename = "lg")]
    large: String,
}

#[derive(Deserialize)]
pub(crate) struct TaxonList {
    pub(crate) items: Vec<Taxon>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Taxon {
    pub(crate) kind: String,
    pub(crate) slug: String,
    pub(crate) name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterList {
    pub(crate) items: Vec<Chapter>,
    pub(crate) total_pages: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chapter {
    slug: String,
    number: f64,
    title: Option<String>,
    is_self_translated: bool,
    published_at: String,
    views_total: i64,
    pub(crate) access: Access,
}

impl Chapter {
    pub(crate) fn to_schapter(&self, is_member: bool) -> SChapter {
        let number_str = chapter_number_string(self.number);
        let name = match self.title.as_deref() {
            Some(title) if title.starts_with("ตอนที่ ") => title.to_owned(),
            Some(title) => format!("ตอนที่ {number_str} {title}"),
            None => format!("ตอนที่ {number_str}"),
        };
        let scanlators = if self.is_self_translated {
            vec!["แปลเอง".to_owned()]
        } else {
            Vec::new()
        };
        let date_upload =
            DateTime::parse_from_rfc3339(&self.published_at).map_or(0, |dt| dt.timestamp_millis());
        SChapter {
            url: self.slug.clone(),
            name,
            chapter_number: f64_to_f32(self.number),
            date_upload,
            number: Some(number_str),
            scanlators,
            content_access: self.access.to_content_access(is_member),
            stats: ChapterStats {
                views: Some(self.views_total),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Access {
    pub(crate) gated: bool,
    public_at: Option<String>,
}

impl Access {
    fn to_content_access(&self, is_member: bool) -> ContentAccess {
        if !self.gated {
            ContentAccess::Open
        } else if is_member {
            ContentAccess::Unlocked
        } else if let Some(unlock_at_ms) = self
            .public_at
            .as_deref()
            .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
            .map(|dt| dt.timestamp_millis())
        {
            ContentAccess::Scheduled { unlock_at_ms }
        } else {
            ContentAccess::Locked
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterPage {
    pub(crate) comic: Comic,
}

#[derive(Deserialize)]
pub(crate) struct PageList {
    pub(crate) pages: Vec<ImagePage>,
}

#[derive(Deserialize)]
pub(crate) struct ImagePage {
    pub(crate) src: String,
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "chapter numbers fit within f32 precision"
)]
const fn f64_to_f32(value: f64) -> f32 {
    value as f32
}

fn collect_external_links(links: &[Url]) -> Vec<ExternalLink> {
    links
        .iter()
        .filter_map(|link| {
            let host = link.host_str()?;
            let label = host.strip_prefix("www.").unwrap_or(host);
            Some(ExternalLink {
                label: label.to_owned(),
                url: link.to_string(),
                language: None,
            })
        })
        .collect()
}

fn collect_trackers(links: &[Url]) -> BTreeMap<MangaTracker, String> {
    let mut trackers = BTreeMap::new();
    if let Some(id) = links
        .iter()
        .find(|link| link.host_str() == Some("anilist.co"))
        .and_then(|link| link.path_segments()?.nth(1))
        .filter(|seg| !seg.is_empty())
    {
        trackers.insert(MangaTracker::AniList, id.to_owned());
    }
    if let Some(id) = links
        .iter()
        .find(|link| link.host_str() == Some("www.mangaupdates.com"))
        .and_then(|link| link.path_segments()?.nth(1))
        .and_then(|seg| {
            seg.parse::<u64>()
                .ok()
                .or_else(|| u64::from_str_radix(seg, 36).ok())
        })
    {
        trackers.insert(MangaTracker::MangaUpdates, id.to_string());
    }
    trackers
}
