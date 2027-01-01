use super::{BASE, Result, error};
use ext_common::{
    api::{self, ChapterThumbnail, ContentRating, MangasPage, SChapter, SManga},
    markdown::MarkdownDescription,
};
use serde::{
    Deserialize, Deserializer,
    de::{IgnoredAny, MapAccess, Visitor},
};
use url::Url;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Listing {
    #[serde(alias = "rows", alias = "topSeries")]
    series: Vec<Series>,
    #[serde(default)]
    current_page: i64,
    #[serde(default)]
    total_pages: i64,
    #[serde(default)]
    page: i64,
    #[serde(default)]
    per_page: i64,
    #[serde(default)]
    total: i64,
}
impl Listing {
    pub(crate) fn page(self) -> MangasPage {
        MangasPage {
            mangas: self
                .series
                .into_iter()
                .filter(|s| !s.novel())
                .map(|s| s.manga(false))
                .collect(),
            has_next_page: self.current_page < self.total_pages
                || self.total > self.page.saturating_mul(self.per_page),
        }
    }
}

#[derive(Deserialize)]
struct Name {
    name: String,
    #[serde(rename = "Staff")]
    staff: Option<Role>,
}
#[derive(Deserialize)]
struct Role {
    role: Option<String>,
}
#[derive(Deserialize)]
struct Kind {
    id: String,
}

#[derive(Deserialize)]
pub(crate) struct Series {
    id: String,
    title: String,
    cover: Option<String>,
    summary: Option<String>,
    #[serde(default, deserialize_with = "titles")]
    synonyms: Vec<String>,
    rating: Option<String>,
    rates_count: Option<i32>,
    #[serde(default)]
    over17: bool,
    #[serde(default)]
    staff: Vec<Name>,
    #[serde(default)]
    categories: Vec<Name>,
    translation_status: Option<String>,
    #[serde(rename = "seriesType")]
    kind: Option<Kind>,
}

fn titles<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Vec<String>, D::Error> {
    struct Titles;
    impl<'de> Visitor<'de> for Titles {
        type Value = Vec<String>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("synonyms by language")
        }
        fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
            Ok(vec![])
        }
        fn visit_map<A: MapAccess<'de>>(
            self,
            mut map: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            #[derive(Deserialize)]
            #[serde(untagged)]
            enum Entry {
                One(String),
                Many(Vec<String>),
            }
            let mut out = Vec::new();
            while let Some((_, value)) = map.next_entry::<IgnoredAny, Option<Entry>>()? {
                match value {
                    Some(Entry::One(s)) => out.push(s),
                    Some(Entry::Many(v)) => out.extend(v),
                    None => {}
                }
            }
            Ok(out)
        }
    }
    d.deserialize_any(Titles)
}

fn joined<'a>(names: impl Iterator<Item = &'a Name>) -> Option<String> {
    let text = names
        .map(|n| n.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    (!text.is_empty()).then_some(text)
}

impl Series {
    pub(crate) fn novel(&self) -> bool {
        self.kind.as_ref().is_some_and(|k| k.id == "99")
    }
    fn staff(&self, role: &str) -> Option<String> {
        joined(
            self.staff
                .iter()
                .filter(|s| s.staff.as_ref().and_then(|r| r.role.as_deref()) == Some(role)),
        )
    }
    fn description(&self) -> Option<String> {
        let mut md = MarkdownDescription::default();
        if let Some(value) = self
            .rating
            .as_ref()
            .and_then(|r| r.parse::<f64>().ok())
            .filter(|v| v.is_finite())
        {
            let halves = (0..10).filter(|&i| value > f64::from(i) + 0.5).count();
            let votes = self.rates_count.map_or_default(|n| format!(" ({n})"));
            let number = (value * 100.0 / 10.0).round() / 10.0;
            md.info(&format!(
                "{}{}{} {number}{votes}",
                "★".repeat(halves / 2),
                "✬".repeat(halves % 2),
                "☆".repeat(5 - halves.div_ceil(2))
            ));
        }
        md.description_text(self.summary.as_deref().unwrap_or_default());
        md.alt_titles(&self.alt_titles(), "Alternative Names");
        md.build()
    }
    fn alt_titles(&self) -> Vec<String> {
        let title = self.title.trim().to_lowercase();
        self.synonyms
            .iter()
            .filter(|s| s.trim().to_lowercase() != title)
            .cloned()
            .collect()
    }
    pub(crate) fn manga(self, initialized: bool) -> SManga {
        SManga {
            url: format!("{}/{}", self.id, self.title),
            author: self.staff("Author"),
            artist: self.staff("Artist"),
            alt_titles: self.alt_titles(),
            rating: self
                .rating
                .as_deref()
                .and_then(|v| v.parse().ok())
                .and_then(|v| ext_common::metadata::rating_from_scale(v, 10.0, self.rates_count)),
            description: self.description(),
            thumbnail_url: self.cover.map(|cover| {
                let stem = cover.rsplit_once('.').map_or(cover.as_str(), |v| v.0);
                format!("{BASE}/uploads/manga/cover/{}/large_{stem}.webp", self.id)
            }),
            title: Some(self.title),
            genre: joined(self.categories.iter()),
            genres: self.categories.into_iter().map(|n| n.name).collect(),
            status: match self.translation_status.as_deref() {
                Some("ongoing") => api::STATUS_ONGOING,
                Some("completed") => api::STATUS_COMPLETED,
                Some("dropped") => 7,
                Some("cancelled") => api::STATUS_CANCELLED,
                Some("licensed") => api::STATUS_LICENSED,
                Some("hiatus") => api::STATUS_ON_HIATUS,
                _ => api::STATUS_UNKNOWN,
            },
            content_rating: self.over17.then_some(ContentRating::Mature),
            initialized,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Chapters {
    chapters: Vec<ChapterReleases>,
}
#[derive(Deserialize)]
struct ChapterReleases {
    chapter: String,
    title: Option<String>,
    releases: Vec<Release>,
}
#[derive(Deserialize)]
struct Release {
    id: String,
    created_at: Option<String>,
    #[serde(default)]
    teams: Vec<Name>,
    thumbnail_meta: Option<Thumbnail>,
}
#[derive(Deserialize)]
struct Thumbnail {
    path: String,
    width: i32,
    height: i32,
}

impl Chapters {
    pub(crate) fn flatten(self, manga: &str) -> Result<Vec<SChapter>> {
        let base = Url::parse(BASE).map_err(error)?;
        let mut out = vec![];
        for chapter in self.chapters {
            let number = chapter
                .chapter
                .strip_suffix(".00")
                .unwrap_or(&chapter.chapter);
            let name = chapter
                .title
                .filter(|t| !t.is_empty())
                .map_or_else(|| number.to_owned(), |t| format!("{number} - {t}"));
            for r in chapter.releases {
                let thumbnail = if let Some(t) = r.thumbnail_meta {
                    ChapterThumbnail::clamped(
                        base.join(&t.path).map_err(error)?.as_str(),
                        f64::from(t.width) / f64::from(t.height),
                    )
                } else {
                    None
                };
                out.push(SChapter {
                    url: format!("{manga}/{number}#{}", r.id),
                    name: name.clone(),
                    number: chapter
                        .chapter
                        .parse::<f64>()
                        .ok()
                        .filter(|n| n.is_finite())
                        .map(ext_common::metadata::chapter_number_string),
                    chapter_number: chapter.chapter.parse().unwrap_or(-1.),
                    date_upload: r
                        .created_at
                        .and_then(|s| chrono::DateTime::parse_from_rfc3339(&s).ok())
                        .map_or(0, |d| d.timestamp_millis()),
                    scanlator: joined(r.teams.iter()),
                    scanlators: r.teams.into_iter().map(|n| n.name).collect(),
                    thumbnail,
                    ..SChapter::default()
                });
            }
        }
        Ok(out)
    }
}
