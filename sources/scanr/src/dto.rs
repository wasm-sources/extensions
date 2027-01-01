use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};
use serde::Deserialize;
use serde_json::Map;

use crate::ordered::OrderedMap;

#[derive(Clone, Deserialize)]
pub(crate) struct Serie {
    pub slug: String,
    pub title: String,
    description: String,
    artist: String,
    author: String,
    cover: String,
    #[serde(default)]
    pub os: bool,
    chapters: OrderedMap<Chapter>,
    #[serde(default)]
    completed: bool,
    #[serde(default)]
    pub konami: bool,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Chapter {
    title: String,
    volume: String,
    #[serde(rename = "last_updated")]
    last_updated: String,
    groups: OrderedMap<String>,
}

impl Serie {
    pub(crate) fn to_smanga(&self, initialized: bool) -> SManga {
        SManga {
            url: format!("/{}", self.slug),
            title: Some(if self.konami {
                format!("[+18] {}", self.title)
            } else {
                self.title.clone()
            }),
            artist: Some(self.artist.clone()),
            author: Some(self.author.clone()),
            description: Some(self.description.clone()),
            genre: None,
            status: if self.os || self.completed { 2 } else { 1 },
            thumbnail_url: Some(self.cover.clone()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized,
            memo: Map::new(),
            ..Default::default()
        }
    }

    pub(crate) fn chapter_list(&self) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters: Vec<SChapter> = self
            .chapters
            .entries()
            .iter()
            .map(|(number, chapter)| self.to_schapter(number, chapter))
            .collect::<Result<Vec<_>, SourceError>>()?;
        chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
        Ok(chapters)
    }

    fn to_schapter(&self, number: &str, chapter: &Chapter) -> Result<SChapter, SourceError> {
        let name = if self.os {
            if chapter.title.trim().is_empty() {
                "One Shot".to_owned()
            } else {
                format!("One Shot – {}", chapter.title)
            }
        } else {
            let mut name = String::new();
            if !chapter.volume.trim().is_empty() {
                name.push_str("Vol. ");
                name.push_str(&chapter.volume);
                name.push(' ');
            }
            name.push_str("Ch. ");
            name.push_str(number);
            if !chapter.title.trim().is_empty() {
                name.push_str(" – ");
                name.push_str(&chapter.title);
            }
            name
        };
        let scanlator = chapter
            .groups
            .first()
            .map_or_else(String::new, |(key, _)| key.clone());
        let date_upload = chapter
            .last_updated
            .parse::<i64>()
            .map_err(|error| SourceError::Other(error.to_string()))?
            .saturating_mul(1000);
        Ok(SChapter {
            url: format!("/{}/{}", self.slug, number.replace('.', "-")),
            name,
            chapter_number: number.parse::<f32>().unwrap_or(-1.0),
            scanlator: Some(scanlator),
            date_upload,
            memo: Map::new(),
            ..Default::default()
        })
    }

    pub(crate) fn chapter(&self, key: &str) -> Result<&Chapter, SourceError> {
        self.chapters
            .get(key)
            .ok_or_else(|| SourceError::Other(format!("no chapter {key}")))
    }
}

impl Chapter {
    pub(crate) fn proxy(&self) -> Result<&str, SourceError> {
        self.groups
            .first()
            .map(|(_, value)| value.as_str())
            .ok_or_else(|| SourceError::Other("no chapter group".to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn serie(json: &str) -> Serie {
        serde_json::from_str(json).expect("serie")
    }

    #[test]
    fn chapter_names_follow_volume_title_and_one_shot_rules() {
        let one_shot = serie(
            r#"{
                "slug": "among-us",
                "title": "Among Us",
                "description": "d",
                "artist": "a",
                "author": "a",
                "cover": "c",
                "os": true,
                "chapters": {"0": {"title": "Among Us", "volume": "", "last_updated": "1647990000", "groups": {"ScanR": "/proxy/api/imgchest/chapter/x"}}}
            }"#,
        );
        let chapters = one_shot.chapter_list().expect("chapters");
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().name, "One Shot – Among Us");
        assert_eq!(chapters.first().unwrap().url, "/among-us/0");
        assert_eq!(chapters.first().unwrap().chapter_number, 0.0);
        assert_eq!(
            chapters.first().unwrap().scanlator.as_deref(),
            Some("ScanR")
        );
        assert_eq!(chapters.first().unwrap().date_upload, 1_647_990_000_000);

        let series = serie(
            r#"{
                "slug": "s",
                "title": "S",
                "description": "d",
                "artist": "a",
                "author": "a",
                "cover": "c",
                "chapters": {
                    "1": {"title": "Start", "volume": "", "last_updated": "5", "groups": {"G": "p"}},
                    "1.5": {"title": "", "volume": "2", "last_updated": "10", "groups": {"G": "p"}}
                }
            }"#,
        );
        let chapters = series.chapter_list().expect("chapters");
        assert_eq!(chapters.first().unwrap().name, "Vol. 2 Ch. 1.5");
        assert_eq!(chapters.first().unwrap().url, "/s/1-5");
        assert_eq!(chapters.first().unwrap().chapter_number, 1.5);
        assert_eq!(chapters.get(1).unwrap().name, "Ch. 1 – Start");
    }

    #[test]
    fn status_and_titles_come_from_the_flags() {
        let completed = serie(
            r#"{
                "slug": "s",
                "title": "Title",
                "description": "d",
                "artist": "a",
                "author": "a",
                "cover": "c",
                "completed": true,
                "konami": true,
                "chapters": {}
            }"#,
        );
        let manga = completed.to_smanga(false);
        assert_eq!(manga.title.as_deref(), Some("[+18] Title"));
        assert_eq!(manga.status, 2);
        assert_eq!(manga.url, "/s");
        assert!(!manga.initialized);
    }
}
