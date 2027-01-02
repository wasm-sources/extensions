use std::sync::LazyLock;

use ext_common::api::SManga;
use regex::Regex;
use serde::Deserialize;
use unicode_normalization::UnicodeNormalization;
use url::Url;

const LONG_STRIP_GENRES: &[&str] = &["long strip", "webtoon", "webtoons"];
const LEFT_OUT_GENRES: &[&str] = &["loli", "shota"];

static SUFFIX_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    #[expect(clippy::unwrap_used, reason = "compile-time constant regex")]
    Regex::new(r" \((?:Comic|Manga)\)$").unwrap()
});

#[derive(Clone)]
pub(crate) struct Comic {
    pub(crate) rank: usize,
    pub(crate) series: SeriesDto,
    metadata: MetadataDto,
}

impl Comic {
    pub(crate) fn new(rank: usize, series: SeriesDto, metadata: MetadataDto) -> Self {
        Self {
            rank,
            series,
            metadata,
        }
    }

    pub(crate) fn genres(&self) -> &[String] {
        &self.metadata.genres
    }

    pub(crate) fn has_genre(&self, name: &str) -> bool {
        self.metadata
            .genres
            .iter()
            .any(|g| g.eq_ignore_ascii_case(name))
    }

    pub(crate) fn has_status(&self, status: &str) -> bool {
        self.metadata
            .status()
            .is_some_and(|s| s.eq_ignore_ascii_case(status))
    }

    pub(crate) fn matches(&self, query: &str) -> bool {
        if query.trim().is_empty() {
            return true;
        }
        let mut titles = self.metadata.alt_titles();
        titles.push(self.series.title());
        let folded = fold(query);
        if folded.is_empty() {
            let lower = query.to_lowercase();
            titles.iter().any(|t| t.to_lowercase().contains(&lower))
        } else {
            titles.iter().any(|t| fold(t).contains(&folded))
        }
    }
}

#[derive(Clone, Deserialize)]
pub(crate) struct SeriesDto {
    pub(crate) name: String,
    pub(crate) updated: i64,
    pub(crate) count: i32,
    #[serde(default)]
    pub(crate) views: i64,
    #[serde(default, rename = "week")]
    pub(crate) weekly_views: i64,
    #[serde(default)]
    pub(crate) favorites: i64,
    kind: String,
    epubs: Vec<String>,
}

impl SeriesDto {
    pub(crate) fn is_comic(&self) -> bool {
        self.kind == "comic"
    }

    pub(crate) fn title(&self) -> String {
        to_title(&self.name)
    }

    pub(crate) fn to_smanga(&self, base_url: &str) -> SManga {
        let mut thumb = Url::parse(&format!("{base_url}/api/cover")).ok();
        if let Some(url) = thumb.as_mut() {
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("series", &self.name);
                if let Some(first) = self.epubs.first() {
                    pairs.append_pair("v", first);
                }
            }
            if let Some(q) = url.query().map(|q| q.replace('+', "%20")) {
                url.set_query(Some(&q));
            }
        }
        SManga {
            url: self.name.clone(),
            title: Some(self.title()),
            thumbnail_url: thumb.map(String::from),
            ..Default::default()
        }
    }
}

#[derive(Clone, Deserialize)]
pub(crate) struct MetadataDto {
    #[serde(default)]
    pub(crate) genres: Vec<String>,
    pub(crate) synopsis: Option<String>,
    aliases: Option<String>,
    #[serde(rename = "status")]
    list_status: Option<String>,
    #[serde(rename = "publication_status")]
    series_status: Option<String>,
}

impl MetadataDto {
    pub(crate) fn status(&self) -> Option<&str> {
        self.list_status
            .as_deref()
            .or(self.series_status.as_deref())
    }

    pub(crate) fn alt_titles(&self) -> Vec<String> {
        self.aliases
            .as_deref()
            .map_or_default(|raw| raw.split(", ").map(str::to_owned).collect())
    }

    pub(crate) fn is_long_strip(&self) -> bool {
        self.genres
            .iter()
            .any(|g| LONG_STRIP_GENRES.contains(&g.to_lowercase().as_str()))
    }

    pub(crate) fn is_left_out(&self) -> bool {
        self.genres.iter().any(|genre| {
            let lower = genre.to_lowercase();
            LEFT_OUT_GENRES
                .iter()
                .any(|prefix| lower.starts_with(prefix))
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterListDto {
    pub(crate) rows: Vec<Vec<String>>,
}

#[derive(Deserialize)]
pub(crate) struct PageListDto {
    #[serde(default)]
    pub(crate) urls: Vec<String>,
    pub(crate) error: Option<String>,
}

pub(crate) fn to_title(name: &str) -> String {
    SUFFIX_REGEX.replace(name, "").into_owned()
}

fn fold(input: &str) -> String {
    input
        .nfkd()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
