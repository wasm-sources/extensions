use std::fmt;

use ext_common::api::{SChapter, SManga, SourceError};
use serde::Deserialize;
use serde::de::{Deserializer, MapAccess, Visitor};

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Series {
    pub dir: String,
    pub name: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub thumb: Option<String>,
    pub volumes: Vec<Volume>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Volume {
    pub dir: String,
    pub name: String,
    pub chapters: Vec<Chapter>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Chapter {
    pub dir: String,
    pub name: String,
    pub pages: Vec<String>,
}

impl Series {
    #[must_use]
    pub(crate) fn display_name(&self) -> &str {
        if self.name.is_empty() {
            &self.dir
        } else {
            &self.name
        }
    }

    #[must_use]
    pub(crate) fn cover(&self) -> &str {
        self.thumb.as_deref().unwrap_or("static/nocover.png")
    }

    #[must_use]
    pub(crate) fn to_s_manga(&self, base_url: &str, initialized: bool) -> SManga {
        let status = match self.status.as_deref() {
            Some("Ongoing") => 1,
            Some("Completed") => 2,
            _ => 0,
        };
        SManga {
            url: self.dir.clone(),
            title: Some(self.display_name().to_owned()),
            thumbnail_url: Some(format!("{base_url}{}", self.cover())),
            author: self.author.clone(),
            status,
            initialized,
            ..SManga::default()
        }
    }

    #[must_use]
    pub(crate) fn chapters(&self) -> Vec<SChapter> {
        let mut out = Vec::new();
        for vol in &self.volumes {
            let vol_label = vol.display_name();
            for chap in &vol.chapters {
                let full_dir = format!("{}/{}/{}", self.dir, vol.dir, chap.dir);
                let chapter_number = chapter_number(&full_dir);
                out.push(SChapter {
                    url: full_dir,
                    name: format!("{vol_label} - {}", chap.display_name()),
                    chapter_number,
                    ..SChapter::default()
                });
            }
        }
        out.reverse();
        out
    }

    #[must_use]
    pub(crate) fn find_pages(&self, chapter_url: &str) -> Option<&[String]> {
        for vol in &self.volumes {
            for chap in &vol.chapters {
                if format!("{}/{}/{}", self.dir, vol.dir, chap.dir) == chapter_url {
                    return Some(&chap.pages);
                }
            }
        }
        None
    }
}

impl Volume {
    #[must_use]
    pub(crate) fn display_name(&self) -> &str {
        if self.name.is_empty() {
            &self.dir
        } else {
            &self.name
        }
    }
}

impl Chapter {
    #[must_use]
    pub(crate) fn display_name(&self) -> &str {
        if self.name.is_empty() {
            &self.dir
        } else {
            &self.name
        }
    }
}

#[must_use]
pub(crate) fn chapter_number(full_dir: &str) -> f32 {
    let tail = full_dir
        .rsplit_once('c')
        .map_or(full_dir, |(_, after)| after);
    tail.parse::<f32>()
        .ok()
        .filter(|value| value.is_finite())
        .unwrap_or(-1.0)
}

struct OrderedSeriesMap(Vec<Series>);

impl<'de> Deserialize<'de> for OrderedSeriesMap {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct MapValuesVisitor;

        impl<'de> Visitor<'de> for MapValuesVisitor {
            type Value = OrderedSeriesMap;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a map of series keyed by directory")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut values = Vec::with_capacity(map.size_hint().unwrap_or(0));
                while let Some((_, series)) = map.next_entry::<serde::de::IgnoredAny, Series>()? {
                    values.push(series);
                }
                Ok(OrderedSeriesMap(values))
            }
        }

        deserializer.deserialize_map(MapValuesVisitor)
    }
}

pub(crate) fn parse_series_map(body: &str) -> Result<Vec<Series>, SourceError> {
    let parsed: OrderedSeriesMap = serde_json::from_str(body)
        .map_err(|error| SourceError::Other(format!("invalid series json: {error}")))?;
    Ok(parsed.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_number_parses_digits_after_last_c() {
        assert!((chapter_number("1_YRYR/v21/c173") - 173.0).abs() < f32::EPSILON);
        assert!((chapter_number("1_YRYR/v01/zzc08.5") - 8.5).abs() < f32::EPSILON);
        assert!((chapter_number("1_YRYR/v20/aCover") - (-1.0)).abs() < f32::EPSILON);
        assert!((chapter_number("1_YRYR/v20/zAfterword") - (-1.0)).abs() < f32::EPSILON);
    }

    #[test]
    fn parse_series_map_preserves_json_order_and_fallbacks() {
        let json = r#"{
            "b": {
                "dir": "b_dir",
                "name": "",
                "author": null,
                "status": "Completed",
                "thumb": null,
                "volumes": [
                    {
                        "dir": "v01",
                        "name": "",
                        "chapters": [
                            {"dir": "c01", "name": "", "pages": ["p1.png"]}
                        ]
                    }
                ]
            },
            "a": {
                "dir": "a_dir",
                "name": "Alpha",
                "author": "Author",
                "status": "Ongoing",
                "thumb": "cover.jpg",
                "volumes": []
            }
        }"#;
        let list = parse_series_map(json).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list.first().unwrap().dir, "b_dir");
        assert_eq!(list.first().unwrap().display_name(), "b_dir");
        assert_eq!(list.first().unwrap().cover(), "static/nocover.png");
        let manga = list
            .first()
            .unwrap()
            .to_s_manga("https://example.com/", false);
        assert_eq!(manga.status, 2);
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://example.com/static/nocover.png")
        );
        let chapters = list.first().unwrap().chapters();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().url, "b_dir/v01/c01");
        assert_eq!(chapters.first().unwrap().name, "v01 - c01");
        assert!((chapters.first().unwrap().chapter_number - 1.0).abs() < f32::EPSILON);
        assert_eq!(list.get(1).unwrap().dir, "a_dir");
    }
}
