use chrono::DateTime;
use ext_common::{
    api::{SChapter, SManga},
    markdown::MarkdownDescription,
};
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct Listing {
    pub items: Vec<Series>,
    pub total: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Series {
    pub id: String,
    slug: String,
    title: String,
    cover: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    alternative_title: Option<String>,
    description: Option<String>,
    detailed_summary: Option<String>,
    #[serde(default)]
    detailed_summary_has_spoiler: bool,
    publisher: Option<String>,
    rating: Option<f64>,
    #[serde(default)]
    pub is_adult: bool,
    #[serde(default)]
    genres: Vec<String>,
    status: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    mal_id: Option<i64>,
    manga_baka_id: Option<i64>,
    pub publisher_group: Option<Group>,
}

#[derive(Deserialize)]
pub(crate) struct Group {
    pub name: String,
}

impl Series {
    fn links(&self) -> Vec<(String, String)> {
        let mut links = vec![];
        if let Some(id) = self.manga_baka_id {
            links.push(("MangaBaka".into(), format!("https://mangabaka.org/{id}")));
        }
        if let Some(id) = self.mal_id {
            links.push((
                "MyAnimeList".into(),
                format!("https://myanimelist.net/manga/{id}"),
            ));
        }
        links
    }
    fn description(&self) -> Option<String> {
        let mut md = MarkdownDescription::default();
        if let Some(score) = self.rating.filter(|r| *r > 0.0) {
            let halves = (0..10).filter(|i| score > f64::from(*i) + 0.5).count();
            md.description_text(&format!(
                "{}{}{} {}",
                "★".repeat(halves / 2),
                "✬".repeat(halves % 2),
                "☆".repeat(5 - halves.div_ceil(2)),
                (score * 10.0).round() / 10.0
            ));
        }
        if let Some(html) = self
            .detailed_summary
            .as_deref()
            .filter(|_| !self.detailed_summary_has_spoiler)
            .or(self.description.as_deref())
        {
            md.description_html(html, crate::BASE, false);
        }
        md.field("Publisher", self.publisher.as_deref());
        md.alt_titles(self.alternative_title.as_slice(), "Alternative Names");
        let links = self.links();
        md.links(&links, "Links");
        md.build()
    }

    pub(crate) fn manga(self) -> SManga {
        let links = self.links();
        let description = self.description();
        let mut genres = Vec::new();
        for genre in self
            .kind
            .into_iter()
            .chain(self.genres)
            .chain(self.is_adult.then(|| "Adult".to_owned()))
        {
            if !genres.contains(&genre) {
                genres.push(genre);
            }
        }
        SManga {
            url: self.slug,
            title: Some(self.title),
            thumbnail_url: self.cover,
            author: self.author,
            artist: self.artist,
            description,
            rating: self
                .rating
                .filter(|r| *r > 0.0)
                .and_then(|score| ext_common::metadata::rating_from_scale(score, 10.0, None)),
            alt_titles: self.alternative_title.into_iter().collect(),
            extra_info: [("Publisher", self.publisher)]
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
            external_links: links
                .into_iter()
                .map(|(label, url)| ext_common::api::ExternalLink {
                    label,
                    url,
                    language: None,
                })
                .collect(),
            trackers: [
                (ext_common::api::MangaTracker::MangaBaka, self.manga_baka_id),
                (ext_common::api::MangaTracker::MyAnimeList, self.mal_id),
            ]
            .into_iter()
            .filter_map(|(key, id)| id.map(|id| (key, id.to_string())))
            .collect(),
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            genres,
            status: match self.status.as_deref() {
                Some("ongoing") => 1,
                Some("completed") => 2,
                Some("hiatus") => 6,
                _ => 0,
            },
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chapters {
    pub items: Vec<Chapter>,
    pub total_pages: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chapter {
    #[serde(rename = "chapterKey")]
    key: String,
    #[serde(rename = "chapterNo")]
    number: f64,
    label: String,
    publisher_label: Option<String>,
    episode_title_en: Option<String>,
    release_date: Option<String>,
    translation: Option<Translation>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Translation {
    is_official: bool,
}

fn chapter_number(label: &str) -> Option<f64> {
    label.match_indices("Chapter").find_map(|(i, _)| {
        let rest = &label[i + "Chapter".len()..];
        let digits = rest.strip_prefix(char::is_whitespace)?.trim_start();
        let mut len = digits.bytes().take_while(u8::is_ascii_digit).count();
        if len == 0 {
            return None;
        }
        if let Some(fraction) = digits[len..].strip_prefix('.') {
            len += 1 + fraction.bytes().take_while(u8::is_ascii_digit).count();
        }
        digits[..len].parse().ok()
    })
}

impl Chapter {
    pub(crate) fn convert(self, slug: &str, group: Option<&Group>) -> SChapter {
        let label = self
            .publisher_label
            .unwrap_or_else(|| format!("Chapter {}", self.label));
        let chapter_number = chapter_number(&label).unwrap_or(self.number);
        let name = match self.episode_title_en {
            Some(title) if title.starts_with(&label) => title,
            Some(title) if !label.contains(&title) => format!("{label}: {title}"),
            _ => label,
        };
        let scanlator = if self.translation.is_some_and(|t| !t.is_official) {
            Some("WebtoonLib AI".into())
        } else {
            group.map(|g| g.name.clone())
        };
        SChapter {
            url: format!("{slug}/{}", self.key),
            name,
            number: Some(ext_common::metadata::chapter_number_string(chapter_number)),
            chapter_number: chapter_number.to_string().parse().unwrap_or(-1.0),
            scanlators: scanlator.iter().cloned().collect(),
            scanlator,
            date_upload: self
                .release_date
                .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                .map_or(0, |d| d.timestamp_millis()),
            ..Default::default()
        }
    }
}
