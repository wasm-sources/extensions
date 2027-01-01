use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::Map;

#[derive(Deserialize)]
pub(crate) struct HomeDto {
    #[serde(rename = "topEngagement")]
    pub top_engagement: Vec<EditionCardDto>,
}

#[derive(Deserialize)]
pub(crate) struct EditionListDto {
    pub editions: Vec<EditionCardDto>,
}

#[derive(Deserialize)]
pub(crate) struct SearchDto {
    pub items: Vec<EditionCardDto>,
    #[serde(rename = "has_more")]
    pub has_more: bool,
}

#[derive(Deserialize)]
pub(crate) struct EditionCardDto {
    id: String,
    #[serde(rename = "french_title")]
    french_title: String,
}

impl EditionCardDto {
    #[must_use]
    pub(crate) fn into_manga(self, base_url: &str) -> SManga {
        SManga {
            url: format!("/comics/{}", self.id),
            title: Some(self.french_title),
            thumbnail_url: Some(cover_url(base_url, &self.id)),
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
}

#[derive(Deserialize)]
pub(crate) struct EditionPageDto {
    edition: EditionDto,
    breadcrumbs: Vec<Vec<BreadcrumbDto>>,
}

impl EditionPageDto {
    #[must_use]
    pub(crate) fn into_manga(self, base_url: &str, url: String) -> SManga {
        let genre = self
            .breadcrumbs
            .first()
            .and_then(|crumbs| crumbs.first())
            .map(|breadcrumb| {
                breadcrumb
                    .label
                    .split(" · ")
                    .next()
                    .unwrap_or_default()
                    .to_owned()
            });
        let fields = [
            ("Sommaire", self.edition.labels.join(", ")),
            ("ISBN", self.edition.isbn.clone().unwrap_or_default()),
            (
                "Sortie",
                self.edition.release_date.clone().unwrap_or_default(),
            ),
        ];
        let description = build_description(&fields);
        SManga {
            extra_info: fields
                .into_iter()
                .filter(|(_, v)| !v.trim().is_empty())
                .map(|(label, value)| ext_common::api::ExtraInfo {
                    label: label.into(),
                    value,
                })
                .collect(),
            url,
            title: Some(self.edition.french_title.clone()),
            thumbnail_url: Some(cover_url(base_url, &self.edition.id)),
            artist: None,
            author: None,
            description,
            genre: genre.filter(|genre| !genre.is_empty()),
            status: 2,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }

    #[must_use]
    pub(crate) fn to_chapter(&self, url: String) -> SChapter {
        SChapter {
            url,
            name: "Édition".to_owned(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_date(self.edition.created_at.as_deref()),
            memo: Map::from_iter([(
                "folder".to_owned(),
                serde_json::Value::String(self.edition.link.clone()),
            )]),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct EditionDto {
    id: String,
    #[serde(rename = "french_title")]
    french_title: String,
    link: String,
    isbn: Option<String>,
    #[serde(rename = "release_date")]
    release_date: Option<String>,
    #[serde(rename = "created_at")]
    created_at: Option<String>,
    labels: Vec<String>,
}

#[derive(Deserialize)]
struct BreadcrumbDto {
    label: String,
}

fn cover_url(base_url: &str, id: &str) -> String {
    format!("{base_url}/api/image-proxy/french-editions/{id}?w=800")
}

fn build_description(fields: &[(&str, String)]) -> Option<String> {
    let sections = fields
        .iter()
        .filter_map(|(label, value)| {
            let value = value.trim();
            if value.is_empty() {
                None
            } else {
                Some(format!(
                    "**{}:** {}",
                    escape_markdown(label),
                    escape_markdown(value)
                ))
            }
        })
        .collect::<Vec<_>>();
    if sections.is_empty() {
        None
    } else {
        Some(sections.join(" · "))
    }
}

fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn parse_date(created_at: Option<&str>) -> i64 {
    let Some(text) = created_at else {
        return 0;
    };
    let date = text.get(..10).unwrap_or(text);
    let Ok(date) = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d") else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .map_or(0, |time| time.and_utc().timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_read_as_utc_midnights() {
        assert_eq!(parse_date(Some("2026-06-16")), 1_781_568_000_000);
        assert_eq!(parse_date(Some("2026-06-16T10:00:00Z")), 1_781_568_000_000);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn descriptions_join_fields_on_one_line() {
        assert_eq!(
            build_description(&[("Sommaire", "A, B".to_owned()), ("ISBN", String::new())])
                .as_deref(),
            Some("**Sommaire:** A, B")
        );
        assert_eq!(
            build_description(&[("Sommaire", "A".to_owned()), ("ISBN", "1".to_owned())]).as_deref(),
            Some("**Sommaire:** A · **ISBN:** 1")
        );
    }
}
